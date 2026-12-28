# HexStudio relay protocol

This documents the repository implementation in `src/mcp/native_relay.rs`, `web_transport.rs`, `server.rs` and `mcp-relay/mcp-relay.mjs`. Examples use placeholders for secrets.

## Device connection

Native mobile opens an outbound WebSocket to `wss://web.rustudio.org/__mcp_ws`. The public endpoint is `https://web.rustudio.org/__mcp/<session>`. A saved HTTPS origin replaces both hosts and ports. With a blank setting, the existing `RUSTUDIO_MCP_RELAY_URL` (full socket URL) and `RUSTUDIO_MCP_PUBLIC_ORIGIN` overrides still apply. The local HTTP server at `http://127.0.0.1:<port>/mcp` is independent. Web uses the page origin or `window.__rswMcpRelayUrl` and `window.__rswMcpPublicOrigin`.

The RFC 6455 upgrade has no Bearer header, session query or subprotocol. Native sends no Origin and does not follow redirects. Browser Origin must match the public origin or an entry in `MCP_ALLOWED_ORIGINS`. The device masks client frames. Each UTF-8 text message contains one JSON object. The relay accepts fragmented messages up to 32 MiB, ignores binary data and answers control ping with pong.

The first two messages are registration and acknowledgement. The device normally generates 16 random hex digits for the session and 32 for the token. Session IDs match `[A-Za-z0-9_-]{8,64}`. The relay returns the public URL used by the app after registration.

```jsonl
{"type":"register","session":"1234567890abcdef","token":"<secret>","require_token":true,"info":{"title":"Place"},"visible":true}
{"type":"registered","session":"1234567890abcdef","mcp_url":"https://relay.example.org/__mcp/1234567890abcdef"}
```

| Direction | JSON fields and behavior |
| --- | --- |
| Device → relay | `settings` carries `token`, `require_token` and `info` on changes. The new token becomes the reconnect credential. Native info includes pid, port, url, title, file, place_id, universe_id, live and mode. |
| Web → relay | `visibility` carries boolean `visible`. Native registers with `visible: true`. |
| Device ↔ relay | JSON `{"type":"ping"}` receives `{"type":"pong"}`. The relay separately sends WebSocket control pings every 20 seconds. |
| Relay → device | `clients` carries `clients: [{id,name,last_seen_ms}]` and `oauth_clients: [{client_id,name}]`. Presence expires after 10 minutes of inactivity when the list refreshes. |
| Relay → device | `error` carries `message`. Invalid session or owner mismatch closes with 1008, capacity with 1013. |

## Streamable HTTP

Clients POST one JSON-RPC 2.0 object to `/__mcp/<session>` or `/__mcp/<session>/mcp` (optional trailing slash). Use `Content-Type: application/json`, `Accept: application/json, text/event-stream` and `Authorization: Bearer <token>`. The relay checks the static token or an unexpired OAuth access token bound to this session. The existing parser also accepts a raw token in Authorization. Only explicit `require_token: false` disables this check. The relay consumes credentials locally and leaves the header out of WebSocket requests.

Unknown sessions and wrong or missing credentials return 401 with `WWW-Authenticate: Bearer resource_metadata="<origin>/.well-known/oauth-protected-resource<request-path>"`. The default failed-auth limit is 30 per IP per minute, then 429 with `Retry-After: 60`. OPTIONS returns 204 with CORS headers before auth. Authenticated HEAD returns 200. GET returns 405. DELETE removes the supplied `Mcp-Session-Id` from client presence and returns 200. Standalone GET `/health` returns plain `ok`. GET `/__mcp_health` reports JSON health and the active socket count.

For each call the relay makes a fresh 24-hex-digit request ID. The lines below show HTTP body, relay → device, device → relay and HTTP 200 body, in order. The JSON-RPC ID stays inside the message. The relay matches concurrent responses by the outer ID.

```jsonl
{"jsonrpc":"2.0","id":7,"method":"ping"}
{"type":"request","id":"0123456789abcdef01234567","client":"client","message":{"jsonrpc":"2.0","id":7,"method":"ping"}}
{"type":"response","id":"0123456789abcdef01234567","response":{"jsonrpc":"2.0","id":7,"result":{}},"initialized":null}
{"jsonrpc":"2.0","id":7,"result":{}}
```

- For `initialize`, HexStudio sets outer `initialized` to the client name with optional version. The relay returns a new 32-hex-digit `Mcp-Session-Id` and `Mcp-Protocol-Version` from `result.protocolVersion`. Send both on later calls. The ID selects the client display name and does not authorize access. HexStudio supports 2025-11-25, 2025-06-18, 2025-03-26 and 2024-11-05.
- Notifications with missing or null ID receive 202 immediately without forwarding. A null device response also yields 202 before streaming. Invalid JSON returns 400 and bodies over 32 MiB return 413.
- Fast calls return JSON. Only `tools/call` with `text/event-stream` in Accept still pending at 1.5 seconds starts HTTP 200 SSE. The relay sends `: keepalive\n\n` immediately and every 8 seconds, then `event: message\ndata: <compact JSON-RPC response>\n\n` and closes. There is no separate GET stream or replay.
- Calls wait up to 2.5 seconds for a disconnected session to reattach and up to 10 minutes after dispatch. Socket loss aborts outstanding calls. Delivery failures become an MCP result with `isError: true` for tool calls or JSON-RPC error −32000 otherwise.

## OAuth and reconnects

GET `/.well-known/oauth-protected-resource` supports the endpoint suffix and the endpoint-relative metadata form. GET `/.well-known/oauth-authorization-server` or `/.well-known/openid-configuration` advertises the following routes under `/__mcp_oauth/`.

1. POST `register` accepts JSON client metadata including `redirect_uris`. GET `authorize` uses `response_type=code`, `client_id`, `redirect_uri`, `state`, the endpoint as `resource` (or explicit `session`) and PKCE S256 for public clients.
2. The relay sends `auth_request` with `auth_id`, `client_name`, `client_id`. HexStudio replies with `auth_decision` containing `auth_id` and boolean `approved`. The consent page polls GET `status?auth_id=…` or submits POST `authorize` with form fields `auth_id`, `action`, `session_id`, `token`.
3. POST `token` accepts form or JSON for `authorization_code` or `refresh_token`. Client authentication can be none, Basic or a posted secret. Codes last 5 minutes, access tokens 1 hour and refresh tokens 30 days. Device frames `revoke_client` with `client_id` or `revoke_all` revoke grants.

Native requires `registered` within 10 seconds. It pings every 25 seconds with a 10-second deadline. Any text, control ping or pong clears the ping deadline. Foreground resume probes an open socket with a 4-second deadline and interrupts backoff. A missed ping or failed resume send triggers an immediate reconnect. Other connection failures retry after 1, 2, 4, then 8 seconds repeatedly. Registration resets the counter. A relay error that ends the connection parks the worker until resume or restart. Web uses the same backoff and 25-second JSON ping cadence, reporting visibility changes and reconnecting on foreground if the socket is not open.

The same owner token can replace a stale socket. Disconnected sessions are eligible for eviction after 15 minutes without active OAuth grants. Pending approval requests are sent again on registration. Tool calls are never replayed automatically.
