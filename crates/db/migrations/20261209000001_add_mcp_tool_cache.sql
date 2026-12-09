-- Add persistent MCP server tool catalog cache for sub-millisecond cold-start agent assembly.
-- Config fingerprints store SHA-256 digests only (never raw env vars, URLs, or auth headers).

CREATE TABLE IF NOT EXISTS mcp_tool_cache (
    server_name TEXT PRIMARY KEY,
    config_fingerprint TEXT NOT NULL,
    tools_json TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER
);
