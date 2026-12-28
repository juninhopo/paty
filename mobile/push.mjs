// Zero-dependency Web Push (RFC 8291 aes128gcm + RFC 8292 VAPID ES256)
// Works natively with Apple iOS Safari PWA (web.push.apple.com) and Chrome/Firefox.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

function b64url(buf) {
  return Buffer.from(buf)
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}

function fromB64url(str) {
  const pad = "=".repeat((4 - (str.length % 4)) % 4);
  return Buffer.from(str.replace(/-/g, "+").replace(/_/g, "/") + pad, "base64");
}

function hmacSha256(key, data) {
  return crypto.createHmac("sha256", key).update(data).digest();
}

export function loadOrCreateVapid(configDir) {
  const file = path.join(configDir, "mobile-vapid.json");
  if (fs.existsSync(file)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(file, "utf8"));
      if (parsed.privatePem && parsed.publicKey) return parsed;
    } catch (_) {}
  }
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ec", {
    namedCurve: "prime256v1",
  });
  const spki = publicKey.export({ type: "spki", format: "der" });
  // Uncompressed P-256 point is the last 65 bytes of the SPKI DER structure (starts with 0x04).
  const rawPub = spki.subarray(spki.length - 65);
  const vapid = {
    publicKey: b64url(rawPub),
    privatePem: privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
  };
  fs.mkdirSync(configDir, { recursive: true, mode: 0o700 });
  fs.writeFileSync(file, JSON.stringify(vapid, null, 2), { mode: 0o600 });
  return vapid;
}

function buildVapidAuthHeader(endpoint, vapid) {
  const aud = new URL(endpoint).origin;
  const header = b64url(JSON.stringify({ typ: "JWT", alg: "ES256" }));
  const payload = b64url(
    JSON.stringify({
      aud,
      exp: Math.floor(Date.now() / 1000) + 12 * 3600,
      sub: process.env.PATY_VAPID_SUBJECT || "https://github.com/juninhopo/paty",
    })
  );
  const signingInput = `${header}.${payload}`;
  const sig = crypto.sign("sha256", Buffer.from(signingInput), {
    key: vapid.privatePem,
    dsaEncoding: "ieee-p1363",
  });
  const jwt = `${signingInput}.${b64url(sig)}`;
  return `vapid t=${jwt}, k=${vapid.publicKey}`;
}

function encryptPayload(plaintextStr, p256dhB64, authB64) {
  const uaPublic = fromB64url(p256dhB64);
  const authSecret = fromB64url(authB64);

  const ecdh = crypto.createECDH("prime256v1");
  ecdh.generateKeys();
  const asPublic = ecdh.getPublicKey(); // 65 bytes uncompressed
  const sharedSecret = ecdh.computeSecret(uaPublic);

  const prkKey = hmacSha256(authSecret, sharedSecret);
  const keyInfo = Buffer.concat([
    Buffer.from("WebPush: info\0", "utf8"),
    uaPublic,
    asPublic,
    Buffer.from([0x01]),
  ]);
  const ikm = hmacSha256(prkKey, keyInfo);

  const salt = crypto.randomBytes(16);
  const prk = hmacSha256(salt, ikm);

  const cek = hmacSha256(
    prk,
    Buffer.concat([Buffer.from("Content-Encoding: aes128gcm\0", "utf8"), Buffer.from([0x01])])
  ).subarray(0, 16);

  const nonce = hmacSha256(
    prk,
    Buffer.concat([Buffer.from("Content-Encoding: nonce\0", "utf8"), Buffer.from([0x01])])
  ).subarray(0, 12);

  const padded = Buffer.concat([Buffer.from(plaintextStr, "utf8"), Buffer.from([0x02])]);
  const cipher = crypto.createCipheriv("aes-128-gcm", cek, nonce);
  const encrypted = Buffer.concat([cipher.update(padded), cipher.final()]);
  const tag = cipher.getAuthTag();

  const header = Buffer.alloc(16 + 4 + 1 + asPublic.length);
  salt.copy(header, 0);
  header.writeUInt32BE(4096, 16);
  header.writeUInt8(asPublic.length, 20);
  asPublic.copy(header, 21);

  return Buffer.concat([header, encrypted, tag]);
}

export async function sendWebPush(subscription, payloadObj, vapid) {
  const body = encryptPayload(
    JSON.stringify(payloadObj),
    subscription.keys.p256dh,
    subscription.keys.auth
  );
  const authHeader = buildVapidAuthHeader(subscription.endpoint, vapid);
  const resp = await fetch(subscription.endpoint, {
    method: "POST",
    headers: {
      Authorization: authHeader,
      "Content-Encoding": "aes128gcm",
      "Content-Type": "application/octet-stream",
      TTL: "60",
      Urgency: "high",
    },
    body,
  });
  return { status: resp.status, ok: resp.ok, gone: resp.status === 404 || resp.status === 410 };
}
