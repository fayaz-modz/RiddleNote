// src/format.ts
var e = {
	format: "Daily/YYYY-MM-DD",
	templatePath: "",
	template: "# {{title}}\n\n"
}, t = [
	"Sun",
	"Mon",
	"Tue",
	"Wed",
	"Thu",
	"Fri",
	"Sat"
], n = [
	"Sunday",
	"Monday",
	"Tuesday",
	"Wednesday",
	"Thursday",
	"Friday",
	"Saturday"
], r = [
	"Jan",
	"Feb",
	"Mar",
	"Apr",
	"May",
	"Jun",
	"Jul",
	"Aug",
	"Sep",
	"Oct",
	"Nov",
	"Dec"
], i = [
	"January",
	"February",
	"March",
	"April",
	"May",
	"June",
	"July",
	"August",
	"September",
	"October",
	"November",
	"December"
];
function a(e) {
	return String(e).padStart(2, "0");
}
function o(e, o) {
	let s = String(e.getFullYear()), c = s.slice(-2), l = a(e.getMonth() + 1), u = a(e.getDate()), d = a(e.getHours()), f = a(e.getMinutes()), p = a(e.getSeconds()), m = e.getDay(), h = e.getMonth();
	return o.replace(/YYYY|YY|MMMM|MMM|MM|DD|dddd|ddd|HH|mm|ss/g, (e) => {
		switch (e) {
			case "YYYY": return s;
			case "YY": return c;
			case "MMMM": return i[h];
			case "MMM": return r[h];
			case "MM": return l;
			case "DD": return u;
			case "dddd": return n[m];
			case "ddd": return t[m];
			case "HH": return d;
			case "mm": return f;
			case "ss": return p;
			default: return e;
		}
	});
}
function s(t, n) {
	let r = o(t, (n || e.format).trim().replace(/^\/+/, "").replace(/\/+$/, "") || e.format);
	return r.endsWith(".md") ? r : `${r}.md`;
}
function c(e) {
	let t = e.split("/").pop() ?? e;
	return t.endsWith(".md") ? t.slice(0, -3) : t;
}
function l(e, t, n) {
	let r = c(n), i = o(t, "YYYY-MM-DD"), a = o(t, "HH:mm");
	return e.replace(/\{\{date:([^}]+)\}\}/g, (e, n) => o(t, n.trim())).replace(/\{\{time:([^}]+)\}\}/g, (e, n) => o(t, n.trim())).replace(/\{\{date\}\}/g, i).replace(/\{\{time\}\}/g, a).replace(/\{\{title\}\}/g, r);
}
function u(t) {
	return {
		format: typeof t?.format == "string" && t.format.trim() ? t.format.trim() : e.format,
		templatePath: typeof t?.templatePath == "string" ? t.templatePath.trim() : "",
		template: typeof t?.template == "string" ? t.template : e.template
	};
}
// src/index.ts
var d = [
	"Su",
	"Mo",
	"Tu",
	"We",
	"Th",
	"Fr",
	"Sa"
], f = [
	"January",
	"February",
	"March",
	"April",
	"May",
	"June",
	"July",
	"August",
	"September",
	"October",
	"November",
	"December"
];
function p() {
	let e = window;
	return e.__TAURI__?.core?.invoke ?? e.__TAURI_INTERNALS__?.invoke ?? null;
}
async function m(e) {
	let t = p();
	if (!t) return /* @__PURE__ */ new Set();
	let n = await t("list_vault_tree", { vaultPath: e });
	return new Set(n.filter((e) => !e.isDir).map((e) => e.relPath));
}
async function h(e, t) {
	let n = p();
	if (!n) throw Error("Tauri invoke unavailable");
	return await n("read_vault_file", {
		vaultPath: e,
		relPath: t
	});
}
async function g(e, t) {
	let n = p();
	if (!n) throw Error("Tauri invoke unavailable");
	await n("create_vault_entry", {
		vaultPath: e,
		relPath: t,
		isDir: !1
	});
}
async function _(e, t, n) {
	let r = p();
	if (!r) throw Error("Tauri invoke unavailable");
	await r("write_vault_file", {
		vaultPath: e,
		relPath: t,
		content: n
	});
}
async function v(e, t = /* @__PURE__ */ new Date(), n) {
	let r = u(await e.settings.load().catch(() => ({}))), i = s(t, r.format), a = !1;
	try {
		a = (await m(e.vaultPath)).has(i);
	} catch {
		a = !1;
	}
	if (!a) {
		let n = r.template;
		if (r.templatePath) try {
			n = await h(e.vaultPath, r.templatePath);
		} catch {
			n = r.template;
		}
		let a = l(n, t, i);
		try {
			await g(e.vaultPath, i), a && await _(e.vaultPath, i, a);
		} catch (t) {
			return e.notify.error(String(t), { title: "Daily note" }), null;
		}
	}
	return n ? n(i) : e.nav.openNote(i), i;
}
function y(e, t) {
	return e.getFullYear() === t.getFullYear() && e.getMonth() === t.getMonth() && e.getDate() === t.getDate();
}
var b = /* @__PURE__ */ new Set(), x = {
	onCommand: async (e, t) => {
		e === "open-today" && await v(t, /* @__PURE__ */ new Date());
	},
	onEvent: (e) => {
		if (e === "file:created" || e === "file:deleted" || e === "file:renamed") for (let e of b) e();
	},
	mountView(e, t) {
		let n = /* @__PURE__ */ new Date(), r = n.getFullYear(), i = n.getMonth(), a = "Daily/YYYY-MM-DD", o = /* @__PURE__ */ new Set(), c = !1, l = document.createElement("div");
		l.className = "rn-daily-cal", e.appendChild(l);
		function p() {
			if (c) return;
			l.replaceChildren();
			let e = document.createElement("div");
			e.className = "rn-daily-cal-header";
			let u = document.createElement("button");
			u.type = "button", u.className = "rn-daily-cal-nav", u.setAttribute("aria-label", "Previous month"), u.textContent = "‹", u.onclick = () => {
				i === 0 ? (i = 11, --r) : --i, p();
			};
			let m = document.createElement("span");
			m.className = "rn-daily-cal-title", m.textContent = `${f[i]} ${r}`;
			let h = document.createElement("button");
			h.type = "button", h.className = "rn-daily-cal-nav", h.setAttribute("aria-label", "Next month"), h.textContent = "›", h.onclick = () => {
				i === 11 ? (i = 0, r += 1) : i += 1, p();
			};
			let g = document.createElement("button");
			g.type = "button", g.className = "rn-daily-cal-today", g.textContent = "Today", g.onclick = () => {
				let e = /* @__PURE__ */ new Date();
				r = e.getFullYear(), i = e.getMonth(), v(t.plugin, e, t.openFile).then((e) => {
					e && (o.add(e), p());
				});
			}, e.append(u, m, h, g);
			let _ = document.createElement("div");
			_.className = "rn-daily-cal-weekdays";
			for (let e of d) {
				let t = document.createElement("span");
				t.textContent = e, _.appendChild(t);
			}
			let b = document.createElement("div");
			b.className = "rn-daily-cal-grid";
			let x = new Date(r, i, 1).getDay(), S = new Date(r, i + 1, 0).getDate();
			for (let e = 0; e < 42; e += 1) {
				let c = e - x + 1, l = new Date(r, i, c), u = s(l, a), d = o.has(u), f = document.createElement("button");
				if (f.type = "button", f.className = "rn-daily-cal-day", (c < 1 || c > S) && f.classList.add("is-outside"), y(l, n) && f.classList.add("is-today"), d && f.classList.add("has-note"), f.title = u, f.textContent = String(l.getDate()), f.onclick = () => {
					v(t.plugin, l, t.openFile).then((e) => {
						e && (o.add(e), p());
					});
				}, d) {
					let e = document.createElement("span");
					e.className = "rn-daily-cal-dot", f.appendChild(e);
				}
				b.appendChild(f);
			}
			l.append(e, _, b);
		}
		p();
		function h() {
			Promise.all([t.plugin.settings.load().catch(() => ({})), m(t.vaultPath).catch(() => /* @__PURE__ */ new Set())]).then(([e, t]) => {
				c || (a = u(e).format, o = t, p());
			});
		}
		return h(), b.add(h), () => {
			c = !0, b.delete(h), l.remove();
		};
	},
	mountSettings(e, t) {
		let n = t.settings, r = document.createElement("div");
		r.className = "rn-settings-group", e.appendChild(r);
		let i = "Daily/YYYY-MM-DD", a = "", o = "# {{title}}\n\n", c = document.createElement("div");
		c.className = "rn-setting-row";
		let l = document.createElement("div"), d = document.createElement("div");
		d.className = "rn-setting-title", d.textContent = "Daily note path format";
		let f = document.createElement("div");
		f.className = "rn-setting-desc";
		let p = document.createElement("code");
		f.append("Use slashes for folders: YY/MM/DD, YY-MM-DD, YYMMDD, or Daily/YYYY-MM-DD. Preview: ", p), l.append(d, f);
		let m = document.createElement("input");
		m.type = "text", m.className = "rn-dn-settings-input", m.placeholder = "Daily/YYYY-MM-DD", m.oninput = () => {
			i = m.value, p.textContent = s(/* @__PURE__ */ new Date(), i);
		}, m.onchange = () => void n.save({ format: i }), c.append(l, m);
		let h = document.createElement("div");
		h.className = "rn-setting-row";
		let g = document.createElement("div"), _ = document.createElement("div");
		_.className = "rn-setting-title", _.textContent = "Template file path";
		let v = document.createElement("div");
		v.className = "rn-setting-desc", v.textContent = "Optional vault path (e.g. Templates/Daily.md). Supports {{date}}, {{date:FORMAT}}, {{time}}, {{title}}.", g.append(_, v);
		let y = document.createElement("input");
		y.type = "text", y.className = "rn-dn-settings-input", y.placeholder = "Templates/Daily.md", y.oninput = () => {
			a = y.value;
		}, y.onchange = () => void n.save({ templatePath: a }), h.append(g, y);
		let b = document.createElement("div");
		b.className = "rn-setting-row rn-dn-settings-stack";
		let x = document.createElement("div"), S = document.createElement("div");
		S.className = "rn-setting-title", S.textContent = "Inline template";
		let C = document.createElement("div");
		C.className = "rn-setting-desc", C.textContent = "Used when no template file path is set (or if the file does not exist).", x.append(S, C);
		let w = document.createElement("textarea");
		return w.className = "rn-dn-settings-textarea", w.rows = 5, w.oninput = () => {
			o = w.value;
		}, w.onchange = () => void n.save({ template: o }), b.append(x, w), r.append(c, h, b), n.load().then((e) => {
			let t = u(e);
			i = t.format, a = t.templatePath, o = t.template, m.value = i, p.textContent = s(/* @__PURE__ */ new Date(), i), y.value = a, w.value = o;
		}), () => {
			r.remove();
		};
	}
};
export { x as default };
