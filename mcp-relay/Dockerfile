FROM node:22-bookworm-slim
WORKDIR /app
COPY --chmod=0644 mcp-relay.mjs serve-mcp.mjs ./
ENV MCP_BIND_HOST=0.0.0.0 PORT=8090
EXPOSE 8090
USER node
CMD ["node", "serve-mcp.mjs"]
