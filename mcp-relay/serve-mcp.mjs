#!/usr/bin/env node
// The tunnel router sends MCP HTTP, discovery, OAuth and WebSocket traffic
// directly here. No dependency on the web process or its release directory.
import http from "node:http";
import { createMcpRelay } from "./mcp-relay.mjs";

const host = process.env.MCP_BIND_HOST || "127.0.0.1";
const publicOrigin = process.env.MCP_PUBLIC_ORIGIN || process.env.RENDER_EXTERNAL_URL;
const relay = createMcpRelay({ publicOrigin });
const server = http.createServer((req, res) => {
  if (req.method === "GET" && req.url === "/health") {
    res.writeHead(200, { "Content-Type": "text/plain", "Cache-Control": "no-store" });
    res.end("ok");
    return;
  }
  return relay.serveHttp(req, res);
});
// Cover the entire lifetime, including resets during HTTP parsing and
// handoff to the WebSocket handler. One lost peer must only cost its socket.
server.on("connection", (socket) => {
  socket.on("error", () => socket.destroy());
});
server.on("upgrade", (req, socket, head) => {
  if (!relay.handleUpgrade(req, socket, head)) socket.destroy();
});
server.listen(Number(process.env.PORT || 8090), host, () => {
  console.log(`[rustudio-mcp] listening on ${host}:${server.address().port}`);
});

function shutdown() {
  relay.close();
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 2000).unref();
}
process.once("SIGTERM", shutdown);
process.once("SIGINT", shutdown);
