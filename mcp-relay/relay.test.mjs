import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import test from "node:test";

test("standalone relay authenticates before forwarding and honors live token rotation", { timeout: 15000 }, async (t) => {
  const origin = "https://relay.example.org";
  const child = spawn(process.execPath, ["serve-mcp.mjs"], {
    cwd: import.meta.dirname,
    env: { PORT: "0", RENDER_EXTERNAL_URL: origin },
    stdio: ["ignore", "pipe", "inherit"],
  });
  t.after(() => child.kill());
  const [line] = await once(createInterface({ input: child.stdout }), "line");
  const host = line.split(" ").at(-1);
  const health = await fetch(`http://${host}/health`);
  assert.equal(health.status, 200);
  assert.equal(await health.text(), "ok");

  const session = "1234567890abcdef";
  const token = "initial-test-token";
  const endpoint = `/__mcp/${session}`;
  const studio = new WebSocket(`ws://${host}/__mcp_ws`);
  t.after(() => studio.close());
  const frames = [];
  function next(type) {
    return new Promise(resolve => {
      function receive(event) {
        const frame = JSON.parse(event.data);
        if (frame.type !== type) return;
        studio.removeEventListener("message", receive);
        resolve(frame);
      }
      studio.addEventListener("message", receive);
    });
  }
  studio.addEventListener("message", event => {
    const frame = JSON.parse(event.data);
    if (frame.type === "request") frames.push(frame);
  });
  const send = frame => studio.send(JSON.stringify(frame));
  await once(studio, "open");
  const registered = next("registered");
  send({ type: "register", session, token, require_token: true, visible: true, info: {} });
  assert.equal((await registered).mcp_url, origin + endpoint);

  const message = { jsonrpc: "2.0", id: "vision-1", method: "tools/call", params: { name: "capture_viewport", arguments: { width: 512 } } };
  const post = secret => fetch(`http://${host}${endpoint}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(secret && { Authorization: `Bearer ${secret}` }) },
    body: JSON.stringify(message),
  });
  async function roundTrip(secret) {
    const request = next("request");
    const result = post(secret);
    const frame = await request;
    assert.match(frame.id, /^[a-f0-9]{24}$/);
    assert.deepEqual(frame, { type: "request", id: frame.id, client: "client", message });
    const response = { jsonrpc: "2.0", id: message.id, result: { content: [{ type: "image", mimeType: "image/png", data: "iVBORw==" }] } };
    send({ type: "response", id: frame.id, response });
    const res = await result;
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), response);
  }
  for (const secret of [undefined, "incorrect-token"]) {
    const denied = await post(secret);
    assert.equal(denied.status, 401);
    assert.match(denied.headers.get("www-authenticate"), /^Bearer resource_metadata=/);
  }
  await roundTrip(token);
  const rotated = "updated-test-token";
  const pong = next("pong");
  send({ type: "settings", token: rotated, require_token: true, info: {} });
  send({ type: "ping" });
  await pong;
  assert.equal((await post(token)).status, 401);
  await roundTrip(rotated);
  assert.equal(frames.length, 2);
});
