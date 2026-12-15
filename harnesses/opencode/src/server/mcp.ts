// vybelog's MCP server, as the plugin registers it for each project location
// (docs/08 §3.1). Code Mode is off: vybelog's typed `query` and
// `kind` are what keep calls valid, and Code Mode hides them behind a search.
//
// The value is built from constants and the settings only, and a test checks it
// against `@opencode/plugin`'s schema: one transform that fails validation
// disables the whole plugin.

import type { Settings } from "@vybelog/harness/settings";

export interface RemoteServer {
  type: "remote";
  url: string;
  oauth: false;
  codemode: false;
  timeout: { execution: number };
}

export function mcpServer(settings: Settings, project: string | undefined): RemoteServer {
  const base = settings.connection.server.replace(/\/+$/, "");
  return {
    type: "remote",
    url: project ? `${base}/mcp/${encodeURIComponent(project)}` : `${base}/mcp`,
    oauth: false,
    codemode: false,
    // opencode's unit, milliseconds (checked under the e2e harness).
    timeout: { execution: Math.round(settings.agent.mcp_timeout_s * 1000) },
  };
}
