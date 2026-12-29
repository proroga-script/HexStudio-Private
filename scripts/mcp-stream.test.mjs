import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import http from "node:http";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./mcp-stream.mjs", import.meta.url));

test("live preview handles HTTP + relay SSE, forwards the MCP session and releases on exit", async (t) => {
  const actions = [];
  const server = http.createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const { id, method, params } = JSON.parse(body);
    assert.equal(req.headers.authorization, "Bearer mock-token");
    const reply = { jsonrpc: "2.0", id, result: {} };
    if (method === "initialize") {
      res.setHeader("Mcp-Session-Id", "my-session");
      reply.result.protocolVersion = params.protocolVersion;
    } else {
      assert.equal(req.headers["mcp-session-id"], "my-session");
      if (method === "notifications/initialized") {
        res.writeHead(202).end();
        return;
      }
      assert.equal(method, "tools/call");
      assert.equal(params.name, "stream_view");
      const args = params.arguments;
      actions.push(args.action);
      if (args.action === "start") {
        assert.equal(args.max_edge, 320);
        reply.result.structuredContent = { stream_id: "preview" };
      } else {
        assert.equal(args.stream_id, "preview");
        if (args.action === "next") {
          const sequence = actions.length - 1;
          reply.result.content = [{ type: "image", mimeType: "image/jpeg", data: Buffer.from([sequence]).toString("base64") }];
          reply.result.structuredContent = { sequence, frame: { mode: sequence === 1 ? "edit" : "play" } };
          if (sequence === 2) {
            res.writeHead(200, { "Content-Type": "text/event-stream" });
            res.end(`: keepalive\n\nevent: message\ndata: ${JSON.stringify(reply)}\n\n`);
            return;
          }
        }
      }
    }
    res.setHeader("Content-Type", "application/json");
    res.end(JSON.stringify(reply));
  });
  t.after(() => server.close());
  await once(server.listen(0, "127.0.0.1"), "listening");
  const child = spawn(process.execPath, [script], {
    env: { MCP_TOKEN: "mock-token", MCP_URL: `http://127.0.0.1:${server.address().port}/mcp`, STREAM_FRAMES: "2", STREAM_EDGE: "320" },
  });
  const frames = [];
  let stderr = "";
  child.stdout.on("data", (chunk) => frames.push(chunk));
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const [code] = await once(child, "close");
  assert.equal(code, 0, stderr);
  assert.deepEqual(actions, ["start", "next", "next", "stop"]);
  assert.deepEqual(Buffer.concat(frames), Buffer.from([1,2]));
  assert.deepEqual(stderr.trim().split("\n").map((line) => JSON.parse(line).frame.mode), ["edit","play"]);
  assert.doesNotMatch(stderr, /mock-token|preview/);
});
