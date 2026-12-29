#!/usr/bin/env node
// MCP_URL and optionally MCP_TOKEN come from the existing MCP panel.
// node scripts/mcp-stream.mjs | ffplay -f mjpeg -i -
// stdout is a stream of JPEGs. Per-frame metadata goes to stderr.

import { once } from "node:events";

async function main() {
  const env = process.env;
  if (!env.MCP_URL) throw new Error("Set MCP_URL to the editor's MCP endpoint.");
  const url = new URL(env.MCP_URL);
  const local = ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
  if (url.username || url.password || !(url.protocol === "https:" || (local && url.protocol === "http:"))) {
    throw new Error("Use HTTPS or a loopback HTTP URL without credentials.");
  }
  const count = env.STREAM_FRAMES === undefined ? Infinity : Number(env.STREAM_FRAMES);
  if (env.STREAM_FRAMES !== undefined && (!Number.isSafeInteger(count) || count < 1)) {
    throw new Error("STREAM_FRAMES must be a positive integer.");
  }
  let stopped = false;
  const stop = () => { stopped = true; };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  process.stdout.on("error", stop);
  const headers = { "Content-Type": "application/json", Accept: "application/json, text/event-stream" };
  if (env.MCP_TOKEN) headers.Authorization = `Bearer ${env.MCP_TOKEN}`;
  let serial = 0;

  async function rpc(method, params, notify = false) {
    const id = notify ? undefined : ++serial;
    const response = await fetch(url, {
      method: "POST", headers, redirect: "error", signal: AbortSignal.timeout(15000),
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
    });
    if (!response.ok) throw new Error(`MCP HTTP ${response.status}`);
    const sid = response.headers.get("mcp-session-id");
    if (sid) headers["Mcp-Session-Id"] = sid;
    const text = await response.text();
    if (notify) return;
    const sse = response.headers.get("content-type")?.includes("text/event-stream");
    const data = sse ? text.split(/\r?\n/).findLast((line) => line.startsWith("data:"))?.slice(5) : text;
    if (!data) throw new Error("Missing MCP response");
    const reply = JSON.parse(data);
    if (reply.error) throw new Error(reply.error.message);
    if (reply.id !== id) throw new Error("Unexpected MCP response id");
    if (reply.result?.isError) throw new Error(reply.result.content[0]?.text || "Stream failed");
    return reply.result;
  }
  const init = await rpc("initialize", {
    protocolVersion: "2025-11-25", clientInfo: { name: "hex-preview", version: "1" }, capabilities: {},
  });
  headers["Mcp-Protocol-Version"] = init.protocolVersion;
  await rpc("notifications/initialized", {}, true);
  const call = (args) => rpc("tools/call", { name: "stream_view", arguments: args });
  const options = { action: "start" };
  for (const key of ["fps", "edge", "kbps"]) {
    const value = env[`STREAM_${key.toUpperCase()}`];
    if (value !== undefined) options[`max_${key}`] = Number(value);
  }
  const started = await call(options);
  const stream_id = started?.structuredContent?.stream_id;
  if (!stream_id) throw new Error("Missing stream_id");
  try {
    for (let i = 0; !stopped && i < count; ++i) {
      const result = await call({ action: "next", stream_id });
      const image = result.content.find((x) => x.type === "image" && x.mimeType === "image/jpeg");
      if (!image) throw new Error("Missing preview JPEG");
      if (stopped) break;
      if (!process.stdout.write(Buffer.from(image.data, "base64"))) await once(process.stdout, "drain");
      const { frame, sequence, mean_fps, mean_payload_kbps } = result.structuredContent;
      if (!process.stderr.write(JSON.stringify({ sequence, frame, mean_fps, mean_payload_kbps }) + "\n")) {
        await once(process.stderr, "drain");
      }
    }
  } finally {
    await call({ action: "stop", stream_id });
  }
}

main().catch((error) => {
  if (error.code !== "EPIPE") {
    console.error(error.message);
    process.exitCode = 1;
  }
});
