-- Carry only the built-in MCP tools across the TurnForge rename. Preserve all
-- ownership columns and leave custom tools under their original server name.
INSERT INTO tool_access(workspace, principal, channel, name, server, tool)
SELECT workspace, principal, channel, name, 'turnforge-memory', tool
FROM tool_access
WHERE server = 'agent-harness-memory'
  AND tool IN ('memory_search', 'memory_get', 'memory_write', 'memory_update', 'memory_forget')
ON CONFLICT DO NOTHING;

DELETE FROM tool_access
WHERE server = 'agent-harness-memory'
  AND tool IN ('memory_search', 'memory_get', 'memory_write', 'memory_update', 'memory_forget');

PRAGMA user_version = 9;
