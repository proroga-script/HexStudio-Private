# HexStudio MCP relay

Deploy this directory alone. It runs HexStudio Web’s existing relay on Node 22 with no npm dependencies. The session ID arrives **after** WebSocket upgrade, too late to select a Durable Object by session at upgrade time. A single Node process keeps both sides together and preserves the existing OAuth, DNS, socket and file handling.

## Deploy from GitHub to Render

1. Create a **Web Service** from this repository. Set **Root Directory** to `mcp-relay`, choose **Docker** and use `./Dockerfile` in that directory. Keep one instance. Set **Health Check Path** to `/health`.
2. Deploy. Render provides TLS, `PORT` and `RENDER_EXTERNAL_URL`. For a custom domain set `MCP_PUBLIC_ORIGIN` to its HTTPS origin without a path. Check that `curl https://YOUR-SERVICE.onrender.com/health` prints `ok`.
3. In a build containing the setting, open **MCP Server → General → Relay URL** on Android or iOS. Enter the HTTPS origin, tap **Apply**, enable MCP and keep **Require Token** on. Wait for **Connected**. Use **Copy URL** for the client endpoint and **Copy Token** for its Bearer token. Keep HexStudio in the foreground during calls. **Default** restores the original relay.

Use a trusted relay. It sees tokens, place metadata and tool traffic. Applying a new URL preserves the session and token. Rotate the token after switching providers.

A sleeping service or redeploy drops sockets. HexStudio reconnects automatically. To retain OAuth grants across restarts, set `MCP_STATE_FILE` to a private file on a persistent volume writable by the container’s `node` user. It contains secrets. Without it, pair OAuth clients again after a restart.

## Local verification

Run `node --test relay.test.mjs` here. Run `node serve-mcp.mjs` for loopback port 8090. For an end-to-end check with HexStudio’s native transport, leave it running and run the following from the repository root.

```sh
./tools/agent-cargo.sh test --profile agent --locked -p rustudio --lib standalone_relay_bearer_round_trip -- --ignored
```

Set `MCP_TEST_PORT` if using a different local port. See [the wire protocol](PROTOCOL.md) for message examples, authentication and retry timing.
