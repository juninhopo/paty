#!/usr/bin/env node
// Paty Mobile — Mobile-first PWA bridge to ~/.config/paty/daemon.sock
// Zero external dependencies. Binds strictly to 127.0.0.1 and protects all APIs with a PIN + HttpOnly cookie.

import { execFile } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadOrCreateVapid, sendWebPush } from "./push.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PORT = Number(process.env.PATY_MOBILE_PORT || 7788);
const HOST = "127.0.0.1";
const CONFIG_DIR = path.join(os.homedir(), ".config", "paty");
const DAEMON_SOCK = path.join(CONFIG_DIR, "daemon.sock");
const PATY_BIN = process.env.PATY_BIN || "paty";
const AUTH_FILE = path.join(CONFIG_DIR, "mobile-auth.json");
const SUBS_FILE = path.join(CONFIG_DIR, "mobile-push-subs.json");
const TAGS_FILE = path.join(CONFIG_DIR, "tags.json");
const LINKS_FILE = path.join(CONFIG_DIR, "links.json");
const INDEX_HTML_PATH = path.join(__dirname, "index.html");
const SW_JS_PATH = path.join(__dirname, "sw.js");
const ICON_SVG_PATH = path.join(__dirname, "icon.svg");
const APPLE_ICON_PATH = path.join(__dirname, "apple-touch-icon.png");

const vapid = loadOrCreateVapid(CONFIG_DIR);
let pushSubs = [];
try {
  if (fs.existsSync(SUBS_FILE)) {
    const parsed = JSON.parse(fs.readFileSync(SUBS_FILE, "utf8"));
    if (Array.isArray(parsed)) pushSubs = parsed;
  }
} catch (_) {}

function savePushSubs() {
  try {
    fs.writeFileSync(SUBS_FILE, JSON.stringify(pushSubs, null, 2), { mode: 0o600 });
  } catch (_) {}
}

async function broadcastPush(payload) {
  if (pushSubs.length === 0) return;
  const alive = [];
  for (const sub of pushSubs) {
    try {
      const res = await sendWebPush(sub, payload, vapid);
      if (!res.gone) alive.push(sub);
    } catch (_) {
      alive.push(sub);
    }
  }
  if (alive.length !== pushSubs.length) {
    pushSubs = alive;
    savePushSubs();
  }
}

function loadOrCreateAuth(rotatePin = false) {
  fs.mkdirSync(CONFIG_DIR, { recursive: true, mode: 0o700 });
  if (!rotatePin && fs.existsSync(AUTH_FILE)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(AUTH_FILE, "utf8"));
      if (parsed.pin && parsed.cookieSecret) return parsed;
    } catch (_) {}
  }
  const pin = String(crypto.randomInt(100000, 1000000));
  const cookieSecret = crypto.randomBytes(32).toString("hex");
  const auth = { pin, cookieSecret };
  fs.writeFileSync(AUTH_FILE, JSON.stringify(auth, null, 2), { mode: 0o600 });
  return auth;
}

const auth = loadOrCreateAuth(process.argv.includes("--new-pin"));
const validSessions = new Set();
const failedLogins = new Map(); // ip -> { count, resetAt }

function constantTimeEq(a, b) {
  const ba = Buffer.from(String(a));
  const bb = Buffer.from(String(b));
  if (ba.length !== bb.length) return false;
  return crypto.timingSafeEqual(ba, bb);
}

function parseCookies(req) {
  const out = {};
  const raw = req.headers.cookie || "";
  for (const part of raw.split(";")) {
    const idx = part.indexOf("=");
    if (idx > 0) {
      out[part.slice(0, idx).trim()] = decodeURIComponent(part.slice(idx + 1).trim());
    }
  }
  return out;
}

function isAuthed(req) {
  const cookies = parseCookies(req);
  const tok = cookies.paty_sess;
  if (!tok) return false;
  if (validSessions.has(tok)) return true;
  // Also accept HMAC-signed token so sessions survive server restarts!
  const [nonce, sig] = tok.split(".");
  if (!nonce || !sig) return false;
  const expected = crypto.createHmac("sha256", auth.cookieSecret).update(nonce).digest("hex");
  return constantTimeEq(sig, expected);
}

function mintSessionCookie() {
  const nonce = crypto.randomBytes(16).toString("hex");
  const sig = crypto.createHmac("sha256", auth.cookieSecret).update(nonce).digest("hex");
  const tok = `${nonce}.${sig}`;
  validSessions.add(tok);
  return tok;
}

function daemonCall(payload, timeoutMs = 4000) {
  return new Promise((resolve, reject) => {
    const sock = net.createConnection(DAEMON_SOCK);
    let buf = "";
    let settled = false;
    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        sock.destroy();
        reject(new Error("paty daemon timed out"));
      }
    }, timeoutMs);

    sock.on("connect", () => {
      sock.write(JSON.stringify(payload) + "\n");
    });
    sock.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      const nl = buf.indexOf("\n");
      if (nl !== -1 && !settled) {
        settled = true;
        clearTimeout(timer);
        sock.end();
        try {
          resolve(JSON.parse(buf.slice(0, nl)));
        } catch (err) {
          reject(new Error("invalid daemon JSON: " + err.message));
        }
      }
    });
    sock.on("error", (err) => {
      if (!settled) {
        settled = true;
        clearTimeout(timer);
        reject(new Error("paty daemon unavailable (" + err.code + "). Make sure paty is running!"));
      }
    });
  });
}

function readBody(req, limitBytes = 16 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on("data", (c) => {
      total += c.length;
      if (total > limitBytes) {
        reject(new Error("body too large"));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => {
      const raw = Buffer.concat(chunks).toString("utf8");
      if (!raw.trim()) return resolve({});
      try {
        resolve(JSON.parse(raw));
      } catch (e) {
        reject(new Error("invalid json"));
      }
    });
    req.on("error", reject);
  });
}

function sendJson(res, status, data, extraHeaders = {}) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store",
    ...extraHeaders,
  });
  res.end(body);
}

const MANIFEST_JSON = JSON.stringify({
  name: "Paty Mobile",
  short_name: "Paty",
  start_url: "/",
  display: "standalone",
  background_color: "#0b0f17",
  theme_color: "#0b0f17",
  icons: [
    { src: "/apple-touch-icon.png", sizes: "180x180", type: "image/png" },
    { src: "/icon.svg", sizes: "any", type: "image/svg+xml" },
  ],
});

function applyLinks(sessions) {
  let links = {};
  try {
    links = JSON.parse(fs.readFileSync(LINKS_FILE, "utf8"));
  } catch {}
  return sessions.map((s) => {
    const link = links[String(s.id)];
    const ok = link && link.path === s.path && /^[a-z][a-z0-9+.-]*:\/\//i.test(link.url || "");
    return { ...s, link: ok ? link.url : null };
  });
}

function applyTagLayout(sessions) {
  let layouts = {};
  try {
    layouts = JSON.parse(fs.readFileSync(TAGS_FILE, "utf8"));
  } catch {
    return sessions.map((s) => ({ ...s, tag: null }));
  }
  const projectOrder = new Map();
  const slot = new Map();
  const untaggedEnd = new Map();
  for (const [dir, items] of Object.entries(layouts)) {
    let tag = null;
    let firstTagAt = null;
    (Array.isArray(items) ? items : []).forEach((item, i) => {
      if (item && item.tag) {
        tag = item.tag.name;
        if (firstTagAt === null) firstTagAt = i;
      } else if (item && typeof item.term === "number") {
        slot.set(item.term, { pos: i, tag });
      }
    });
    untaggedEnd.set(dir, firstTagAt === null ? Infinity : firstTagAt - 0.5);
  }
  return sessions
    .map((s, i) => {
      if (!projectOrder.has(s.path)) projectOrder.set(s.path, i);
      const known = slot.get(s.id);
      return {
        ...s,
        tag: known ? known.tag : null,
        _proj: projectOrder.get(s.path),
        _pos: known ? known.pos : (untaggedEnd.get(s.path) ?? Infinity),
        _i: i,
      };
    })
    .sort((a, b) => a._proj - b._proj || a._pos - b._pos || a._i - b._i)
    .map(({ _proj, _pos, _i, ...s }) => s);
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url || "/", `http://${HOST}:${PORT}`);
  const p = url.pathname;

  if ((req.method === "GET" || req.method === "HEAD") && (p === "/" || p === "/index.html")) {
    const html = fs.readFileSync(INDEX_HTML_PATH, "utf8");
    res.writeHead(200, {
      "Content-Type": "text/html; charset=utf-8",
      "Cache-Control": "no-store",
    });
    res.end(req.method === "HEAD" ? undefined : html);
    return;
  }

  if ((req.method === "GET" || req.method === "HEAD") && p === "/sw.js") {
    const js = fs.readFileSync(SW_JS_PATH, "utf8");
    res.writeHead(200, {
      "Content-Type": "application/javascript; charset=utf-8",
      "Cache-Control": "no-store",
      "Service-Worker-Allowed": "/",
    });
    res.end(req.method === "HEAD" ? undefined : js);
    return;
  }

  if (req.method === "GET" && p === "/manifest.json") {
    res.writeHead(200, { "Content-Type": "application/manifest+json" });
    res.end(MANIFEST_JSON);
    return;
  }

  if ((req.method === "GET" || req.method === "HEAD") && (p === "/icon.svg" || p === "/favicon.ico")) {
    const svg = fs.readFileSync(ICON_SVG_PATH);
    res.writeHead(200, { "Content-Type": "image/svg+xml", "Cache-Control": "public, max-age=86400" });
    res.end(req.method === "HEAD" ? undefined : svg);
    return;
  }

  if ((req.method === "GET" || req.method === "HEAD") && p === "/apple-touch-icon.png") {
    const png = fs.readFileSync(APPLE_ICON_PATH);
    res.writeHead(200, { "Content-Type": "image/png", "Cache-Control": "public, max-age=86400" });
    res.end(req.method === "HEAD" ? undefined : png);
    return;
  }

  if (req.method === "GET" && p === "/api/me") {
    sendJson(res, 200, { authed: isAuthed(req) });
    return;
  }

  if (req.method === "POST" && p === "/api/login") {
    const ip = req.headers["cf-connecting-ip"] || req.socket.remoteAddress || "local";
    const now = Date.now();
    const rec = failedLogins.get(ip) || { count: 0, resetAt: now + 60_000 };
    if (now > rec.resetAt) {
      rec.count = 0;
      rec.resetAt = now + 60_000;
    }
    if (rec.count >= 6) {
      sendJson(res, 429, { ok: false, error: "Too many attempts. Wait 1 minute." });
      return;
    }
    try {
      const body = await readBody(req);
      if (constantTimeEq(String(body.pin || "").trim(), auth.pin)) {
        failedLogins.delete(ip);
        const tok = mintSessionCookie();
        const isHttps = req.headers["x-forwarded-proto"] === "https";
        const cookie = `paty_sess=${encodeURIComponent(tok)}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000${isHttps ? "; Secure" : ""}`;
        sendJson(res, 200, { ok: true }, { "Set-Cookie": cookie });
      } else {
        rec.count++;
        failedLogins.set(ip, rec);
        sendJson(res, 401, { ok: false, error: "Invalid PIN" });
      }
    } catch (e) {
      sendJson(res, 400, { ok: false, error: e.message });
    }
    return;
  }

  if (!isAuthed(req)) {
    sendJson(res, 401, { ok: false, error: "unauthorized" });
    return;
  }

  try {
    if (req.method === "GET" && p === "/api/push/key") {
      sendJson(res, 200, { ok: true, publicKey: vapid.publicKey, subscribedCount: pushSubs.length });
      return;
    }

    if (req.method === "POST" && p === "/api/push/subscribe") {
      const body = await readBody(req);
      const sub = body && body.subscription;
      if (!sub || !sub.endpoint || !sub.keys || !sub.keys.p256dh || !sub.keys.auth) {
        sendJson(res, 400, { ok: false, error: "invalid push subscription" });
        return;
      }
      pushSubs = pushSubs.filter((s) => s.endpoint !== sub.endpoint);
      pushSubs.push(sub);
      savePushSubs();
      // Send an immediate confirmation push so the user sees it working right away!
      await broadcastPush({
        title: "Paty Mobile",
        body: "Notificações ativadas! Vou te avisar quando OpenCode / Claude terminar.",
      });
      sendJson(res, 200, { ok: true });
      return;
    }

    if (req.method === "POST" && p === "/api/push/test") {
      await broadcastPush({
        title: "Paty Mobile",
        body: "Teste de notificação funcionando!",
      });
      sendJson(res, 200, { ok: true, count: pushSubs.length });
      return;
    }

    if (req.method === "GET" && p === "/api/sessions") {
      const resp = await daemonCall("List");
      const sessions = applyLinks(
        applyTagLayout(
          (resp.Sessions || []).map((s) => ({
            ...s,
            project: path.basename(s.path || ""),
          })),
        ),
      );
      sendJson(res, 200, { ok: true, sessions });
      return;
    }

    if (req.method === "GET" && p === "/api/frame") {
      const id = Number(url.searchParams.get("id"));
      if (!Number.isFinite(id) || id <= 0) {
        sendJson(res, 400, { ok: false, error: "invalid id" });
        return;
      }
      const resp = await daemonCall({ Snapshot: { id } });
      sendJson(res, 200, { ok: true, frame: resp.Frame || null });
      return;
    }

    if (req.method === "POST" && p === "/api/input") {
      const body = await readBody(req);
      const id = Number(body.id);
      if (!Number.isFinite(id) || id <= 0) {
        sendJson(res, 400, { ok: false, error: "invalid id" });
        return;
      }
      let bytes = [];
      if (Array.isArray(body.bytes)) {
        bytes = body.bytes.map((n) => Number(n) & 0xff);
      } else if (typeof body.text === "string") {
        bytes = Array.from(Buffer.from(body.text, "utf8"));
      }
      if (bytes.length > 0) {
        await daemonCall({ Input: { id, bytes } });
      }
      if (body.enter) {
        // Small pause before Enter so interactive TUIs (OpenCode/Claude) process pasted text cleanly.
        await new Promise((r) => setTimeout(r, 40));
        await daemonCall({ Input: { id, bytes: [13] } });
      }
      sendJson(res, 200, { ok: true });
      return;
    }

    if (req.method === "POST" && p === "/api/scroll") {
      const body = await readBody(req);
      const id = Number(body.id);
      const delta = Number(body.delta) || 0;
      // Send scroll at center of terminal so mouse-aware TUIs (OpenCode, Claude, vim) scroll the main pane.
      await daemonCall({ Scroll: { id, delta, col: 45, row: 16 } });
      sendJson(res, 200, { ok: true });
      return;
    }

    if (req.method === "POST" && p === "/api/ack") {
      const body = await readBody(req);
      const id = Number(body.id);
      await daemonCall({ Ack: { id } });
      sendJson(res, 200, { ok: true });
      return;
    }

    if (req.method === "GET" && p === "/api/projects") {
      const devDir = path.join(os.homedir(), "Developer");
      const set = new Map();
      try {
        for (const ent of fs.readdirSync(devDir, { withFileTypes: true })) {
          if (ent.isDirectory() && !ent.name.startsWith(".")) {
            const full = path.join(devDir, ent.name);
            set.set(full, ent.name);
          }
        }
      } catch (_) {}
      try {
        const resp = await daemonCall("List");
        for (const s of resp.Sessions || []) {
          if (s.path) set.set(s.path, path.basename(s.path));
        }
      } catch (_) {}
      const projects = [...set.entries()]
        .map(([fullPath, name]) => ({ name, path: fullPath }))
        .sort((a, b) => a.name.localeCompare(b.name));
      sendJson(res, 200, { ok: true, projects });
      return;
    }

    if (req.method === "POST" && p === "/api/upload") {
      const body = await readBody(req, 16 * 1024 * 1024);
      const b64 = String(body.b64 || "");
      const rawName = String(body.name || "screenshot.png");
      if (!b64) {
        sendJson(res, 400, { ok: false, error: "missing file data" });
        return;
      }
      const safeName = rawName.replace(/[^a-zA-Z0-9._-]/g, "_").slice(-60) || "image.png";
      const dir = path.join(os.tmpdir(), "paty-mobile-uploads");
      fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
      const dest = path.join(dir, `${Date.now()}-${safeName}`);
      const buf = Buffer.from(b64, "base64");
      fs.writeFileSync(dest, buf, { mode: 0o600 });
      sendJson(res, 200, { ok: true, path: dest, size: buf.length });
      return;
    }

    if (req.method === "POST" && p === "/api/transcribe") {
      const body = await readBody(req, 16 * 1024 * 1024);
      const pcm = Buffer.from(String(body.pcm16 || ""), "base64");
      if (pcm.length < 3200) {
        sendJson(res, 400, { ok: false, error: "recording too short" });
        return;
      }
      const dir = path.join(os.tmpdir(), "paty-mobile-uploads");
      fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
      const file = path.join(dir, `${Date.now()}-${crypto.randomBytes(4).toString("hex")}.pcm`);
      fs.writeFileSync(file, pcm, { mode: 0o600 });
      execFile(PATY_BIN, ["transcribe", file], { timeout: 120000 }, (err, stdout, stderr) => {
        fs.rm(file, { force: true }, () => {});
        if (err) {
          sendJson(res, 500, { ok: false, error: String(stderr || err.message).trim().slice(0, 300) });
        } else {
          sendJson(res, 200, { ok: true, text: String(stdout).trim() });
        }
      });
      return;
    }

    if (req.method === "POST" && p === "/api/new") {
      const body = await readBody(req);
      const targetPath = String(body.path || "").trim();
      const title = String(body.title || "shell").trim();
      if (!targetPath) {
        sendJson(res, 400, { ok: false, error: "missing path" });
        return;
      }
      const resp = await daemonCall({
        New: { path: targetPath, title, rows: 36, cols: 100, pixel_width: 0, pixel_height: 0 },
      });
      const id = resp.Opened;
      if (id && body.command) {
        await new Promise((r) => setTimeout(r, 350));
        const cmdBytes = Array.from(Buffer.from(String(body.command) + "\r", "utf8"));
        await daemonCall({ Input: { id, bytes: cmdBytes } });
      }
      sendJson(res, 200, { ok: true, id });
      return;
    }

    sendJson(res, 404, { ok: false, error: "not found" });
  } catch (err) {
    sendJson(res, 502, { ok: false, error: err.message });
  }
});

// Background watcher: notify iPhone via Web Push when any OpenCode / Claude session
// finishes running a prompt (busy: true -> false after >= 4s) or requests attention.
const sessionWatch = new Map(); // id -> { busy, busySince, needsAttention, lastNotified }
setInterval(async () => {
  if (pushSubs.length === 0) return;
  try {
    const resp = await daemonCall("List", 2000);
    const list = resp.Sessions || [];
    const now = Date.now();
    const seen = new Set();
    for (const s of list) {
      seen.add(s.id);
      const prev = sessionWatch.get(s.id);
      const proj = path.basename(s.path || "") || "paty";
      const title = s.title || `Session ${s.id}`;
      if (!prev) {
        sessionWatch.set(s.id, {
          busy: Boolean(s.busy),
          busySince: s.busy ? now : 0,
          needsAttention: Boolean(s.needs_attention),
          lastNotified: 0,
        });
        continue;
      }
      if (s.busy && !prev.busy) {
        prev.busy = true;
        prev.busySince = now;
      } else if (!s.busy && prev.busy) {
        const ranMs = prev.busySince ? now - prev.busySince : 0;
        prev.busy = false;
        prev.busySince = 0;
        if (ranMs >= 4000 && now - prev.lastNotified > 5000) {
          prev.lastNotified = now;
          broadcastPush({
            title: `Paty · ${proj}`,
            body: `Terminou: ${title}`,
            sessionId: s.id,
          });
        }
      }
      if (s.needs_attention && !prev.needsAttention && now - prev.lastNotified > 5000) {
        prev.lastNotified = now;
        broadcastPush({
          title: `Paty · ${proj}`,
          body: `Precisa de atenção: ${title}`,
          sessionId: s.id,
        });
      }
      prev.needsAttention = Boolean(s.needs_attention);
    }
    for (const id of sessionWatch.keys()) {
      if (!seen.has(id)) sessionWatch.delete(id);
    }
  } catch (_) {}
}, 2500);

server.listen(PORT, HOST, () => {
  console.log(`PATY_MOBILE_READY http://${HOST}:${PORT}`);
  console.log(`PATY_MOBILE_PIN ${auth.pin}`);
});
