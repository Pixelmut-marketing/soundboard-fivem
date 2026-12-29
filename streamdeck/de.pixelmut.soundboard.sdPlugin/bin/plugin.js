// Stream-Deck-Plugin für Decoy (früher Soundboard). Spricht mit der App über ihren kleinen Steuerdienst auf 127.0.0.1
// und hält die Tasten aktuell: Namen, aktive Stimme, laufender Song. Ohne Fremdpakete, nur Node.js 24.
'use strict';
const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');

const APP_PORT = 47811;
const A = 'de.pixelmut.soundboard.';
const arg = (k) => { const i = process.argv.indexOf(k); return i >= 0 ? process.argv[i + 1] : undefined; };
const port = arg('-port'), uuid = arg('-pluginUUID'), registerEvent = arg('-registerEvent');

/** Befehl an die App. `wait`: Statusabfrage, die bis zu 20 s auf eine Änderung wartet. */
function call(p, wait) {
	return new Promise((resolve, reject) => {
		const req = http.request({ host: '127.0.0.1', port: APP_PORT, method: 'POST', path: p, agent: false,
			headers: { 'X-Soundboard': '1', 'Content-Length': 0 }, timeout: wait ? 30000 : 3000 }, (res) => {
			let body = '';
			res.setEncoding('utf8');
			res.on('data', (c) => { body += c; });
			res.on('end', () => {
				if (res.statusCode !== 200) return reject(new Error(`HTTP ${res.statusCode}`));
				try { resolve(JSON.parse(body)); } catch (e) { reject(e); }
			});
		});
		req.on('timeout', () => req.destroy(new Error('Zeitüberschreitung')));
		req.on('error', reject);
		req.end();
	});
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Bilder für die Musik-Taste je nach Aufgabe (Start/Pause nutzt die beiden Zustände aus dem Manifest)
const image = (n) => 'data:image/svg+xml;charset=utf8,' + encodeURIComponent(fs.readFileSync(path.join(__dirname, '..', 'imgs', n + '.svg'), 'utf8'));
const MUSIC_IMG = { stop: image('k-music-stop'), restart: image('k-restart') };
// Sound-Taste, die beim zweiten Druck stoppt: solange der Sound läuft, zeigt sie das Stopp-Zeichen
const SOUND_STOP_IMG = image('k-sound-stop');

/** Kontext → { action, settings, state, title, image } aller sichtbaren Tasten */
const keys = new Map();
/** Kontexte, deren Einstellungsfenster gerade offen ist */
const open = new Set();
let board = null, ver = null;
let ws;

function send(o) { if (ws && ws.readyState === 1) ws.send(JSON.stringify(o)); }

const list = (k) => (board && Array.isArray(board[k]) ? board[k] : []);
/** Stimme zu einer Taste: über die feste Kennung, sonst über den Namen (ältere Tasten, auch mit früherem Namen) */
function voiceOf(s) {
	const l = list('voices');
	const v = (s.id != null && l.find((v) => v.id === s.id)) || l.find((v) => !v.alias && v.name === s.name) || l.find((v) => v.name === s.name);
	return v ? l.find((x) => !x.alias && x.i === v.i) || v : null;
}
const playing = () => (board && board.music) || null;
/** Läuft dieser Sound gerade (auch mehrfach übereinander)? */
const soundOn = (id) => id != null && list('playing').includes(id);

/** Lange Namen auf bis zu drei Zeilen umbrechen, so passen sie auf eine Taste */
function wrap(t) {
	const lines = [];
	// überlange Wörter kürzen, sonst schneidet die Taste sie ab
	for (const w of String(t).split(/\s+/).filter(Boolean).map((w) => (w.length > 11 ? w.slice(0, 10) + '…' : w))) {
		const last = lines.length - 1;
		// kurze Zeichen wie „–“ oder „&“ bleiben bei ihrem Wort
		if (last >= 0 && ((lines[last] + ' ' + w).length <= 10 || w.length <= 2)) lines[last] += ' ' + w; else lines.push(w);
	}
	if (lines.length > 3) { lines.length = 3; lines[2] = lines[2].slice(0, 9) + '…'; }
	return lines.join('\n');
}

function paint(ctx) {
	const k = keys.get(ctx);
	if (!k) return;
	const kind = k.action.slice(A.length), s = k.settings || {}, m = playing();
	let state = 0, title, img;
	const named = s.showName !== false;
	if (kind === 'sound') {
		const x = list('sounds').find((x) => x.id === s.id);
		title = named ? (x ? x.name : s.name || 'Sound wählen') : undefined;
		state = soundOn(s.id) ? 1 : 0;
		img = s.again === 'stop' && state ? SOUND_STOP_IMG : null;
	} else if (kind === 'voice') {
		const v = voiceOf(s);
		state = v && board.voice === v.i ? 1 : 0;
		title = named ? (v ? v.name : s.name || 'Stimme wählen') : undefined;
		// Kennung und aktuellen Namen in der Taste merken: übersteht jedes Umbenennen
		if (v && v.id && (s.id !== v.id || s.name !== v.name)) {
			k.settings = { ...s, id: v.id, name: v.name };
			send({ event: 'setSettings', context: ctx, payload: k.settings });
		}
	} else if (kind === 'voice-off') {
		state = list('voices').some((v) => v.off && v.i === board.voice) ? 1 : 0;
	} else if (kind === 'mute') {
		state = board && board.muted ? 1 : 0;
	} else if (kind === 'music') {
		const mode = s.mode || 'toggle';
		if (mode === 'toggle') { state = m && !m.paused ? 1 : 0; title = state ? 'Pause' : 'Play'; img = null; }
		else { title = mode === 'stop' ? 'Stopp' : 'Von vorne'; img = MUSIC_IMG[mode]; }
	} else if (kind === 'song') {
		const x = list('songs').find((x) => x.id === s.id);
		state = m && m.song === s.id && !m.paused ? 1 : 0;
		title = named ? (x ? x.title : s.title || 'Song wählen') : undefined;
	}
	if (img !== undefined && img !== k.image) {
		k.image = img;
		// ohne Bild setzt das Stream Deck die Bilder aus dem Manifest wieder ein
		send({ event: 'setImage', context: ctx, payload: img ? { image: img, target: 0 } : { target: 0 } });
	}
	if (state !== k.state) { k.state = state; send({ event: 'setState', context: ctx, payload: { state } }); }
	const t = title === undefined ? undefined : wrap(title);
	if (t !== k.title) { k.title = t; send({ event: 'setTitle', context: ctx, payload: t === undefined ? { target: 0 } : { title: t, target: 0 } }); }
}

function toUi(ctx) { send({ event: 'sendToPropertyInspector', context: ctx, payload: { online: board !== null, board } }); }
function refresh() { for (const c of keys.keys()) paint(c); for (const c of open) toUi(c); }

async function press(ctx, action, s) {
	const kind = action.slice(A.length), m = playing();
	let p = null;
	// Sound: nochmal drücken startet neu (wie bisher) oder stoppt, je nach Einstellung der Taste
	if (kind === 'sound') p = s.id != null && (!board || list('sounds').some((x) => x.id === s.id)) ? `/sound/${s.id}${s.again === 'stop' ? '/toggle' : ''}` : null;
	else if (kind === 'voice') { const v = voiceOf(s); p = v ? `/voice/${v.i}` : null; }
	else if (kind === 'voice-off') p = '/voice-off';
	else if (kind === 'music') p = `/music/${['toggle', 'stop', 'restart'].includes(s.mode) ? s.mode : 'toggle'}`;
	else if (kind === 'song') p = s.id == null ? null : m && m.song === s.id ? '/music/toggle' : `/song/${s.id}`;
	else if (kind === 'stop') p = '/stop';
	else if (kind === 'mute') p = '/mute';
	if (!p) return send({ event: 'showAlert', context: ctx });
	try { await call(p); } catch { send({ event: 'showAlert', context: ctx }); }
}

function on(m) {
	switch (m.event) {
		case 'willAppear':
			keys.set(m.context, { action: m.action, settings: (m.payload && m.payload.settings) || {}, state: -1, title: null, image: undefined });
			paint(m.context);
			break;
		case 'willDisappear': keys.delete(m.context); open.delete(m.context); break;
		case 'didReceiveSettings': {
			const k = keys.get(m.context);
			if (k) { k.settings = (m.payload && m.payload.settings) || {}; paint(m.context); }
			break;
		}
		case 'keyDown': press(m.context, m.action, (m.payload && m.payload.settings) || {}); break;
		case 'propertyInspectorDidAppear': open.add(m.context); toUi(m.context); break;
		case 'propertyInspectorDidDisappear': open.delete(m.context); break;
		case 'sendToPlugin': open.add(m.context); toUi(m.context); break;
	}
}

async function poll() {
	for (;;) {
		try {
			const r = await call(ver === null ? '/state' : `/state?v=${ver}`, true);
			if (r.v !== ver || board === null) { ver = r.v; board = r.board || {}; refresh(); }
		} catch {
			if (board !== null) { board = null; ver = null; refresh(); }
			await sleep(2000);
		}
	}
}

ws = new WebSocket(`ws://127.0.0.1:${port}`);
ws.addEventListener('open', () => { send({ event: registerEvent, uuid }); poll(); });
ws.addEventListener('message', (e) => { try { on(JSON.parse(e.data)); } catch {} });
// Stream Deck beendet oder startet das Plugin selbst neu
ws.addEventListener('close', () => process.exit(0));
