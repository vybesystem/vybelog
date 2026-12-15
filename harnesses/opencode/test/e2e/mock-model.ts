// A scripted, OpenAI-compatible chat model for the end-to-end tests. Each scenario is keyed by a marker in the turn's last user
// message, and steps through its script by how many tool results have come back
// since that message. Every request is kept, system text and tool list included,
// so a test can see what each session was told.

export interface Call {
  tool: RegExp;
  args: Record<string, unknown>;
}
export type Step = Call | string;

export interface Seen {
  user: string;
  system: string;
  tools: string[];
  answered: number;
  /** The text of the last tool result the request carries, if any. */
  lastTool?: string;
  /** Every message's text, system ones included, as one string. */
  all: string;
}

/** opencode's announcement of a changed instructions block: not the user's turn. */
const isUpdate = (m: Msg) => m.role === "user" && /^\s*<system-update/.test(text(m.content));

type Msg = { role: string; content?: unknown };
type Tool = { function: { name: string; parameters?: { properties?: Record<string, unknown>; required?: string[] } } };

const text = (c: unknown): string =>
  typeof c === "string" ? c : Array.isArray(c) ? c.map((p: { text?: string }) => p?.text ?? "").join("\n") : "";

export function startMock(port: number, scripts: Record<string, Step[]>) {
  const seen: Seen[] = [];
  const server = Bun.serve({
    port,
    hostname: "127.0.0.1",
    async fetch(req) {
      const url = new URL(req.url);
      if (req.method === "GET" && url.pathname.endsWith("/models"))
        return Response.json({ object: "list", data: [{ id: "check", object: "model" }] });
      if (req.method !== "POST") return new Response("not found", { status: 404 });
      const body = (await req.json()) as { messages?: Msg[]; tools?: Tool[]; stream?: boolean };
      const msgs = body.messages ?? [];
      const tools = body.tools ?? [];
      const lastUser = msgs.map((m) => m.role === "user" && !isUpdate(m)).lastIndexOf(true);
      const user = text(msgs[lastUser]?.content);
      const answered = msgs.slice(lastUser + 1).filter((m) => m.role === "tool").length;
      const system = msgs.filter((m) => m.role === "system").map((m) => text(m.content)).join("\n");
      const lastTool = [...msgs].reverse().find((m) => m.role === "tool");
      seen.push({
        user,
        system,
        tools: tools.map((t) => t.function.name),
        answered,
        lastTool: lastTool ? text(lastTool.content) : undefined,
        all: msgs.map((m) => `[${m.role}] ${text(m.content)}`).join("\n"),
      });

      let step: Step = "hello from the mock";
      if (tools.length) {
        const marker = Object.keys(scripts).find((k) => user.includes(k));
        if (marker) step = scripts[marker][answered] ?? `done: ${marker}`;
      } else step = "e2e title";

      let call: { name: string; args: Record<string, unknown> } | undefined;
      if (typeof step !== "string") {
        const t = tools.find((x) => (step as Call).tool.test(x.function.name));
        if (t) call = { name: t.function.name, args: { ...defaultsFor(t), ...step.args } };
        else step = `no tool ${step.tool} among ${tools.map((x) => x.function.name).join(",")}`;
      }
      return respond(body.stream !== false, seen.length, call, typeof step === "string" ? step : "");
    },
  });
  return { seen, stop: () => server.stop(true) };
}

/** Required string arguments the script did not give, filled with a placeholder. */
function defaultsFor(t: Tool): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of t.function.parameters?.required ?? []) out[key] = "e2e";
  return out;
}

function respond(stream: boolean, i: number, call: { name: string; args: Record<string, unknown> } | undefined, content: string) {
  const id = `chatcmpl-${i}`;
  const created = Math.floor(Date.now() / 1000);
  const usage = { prompt_tokens: 100, completion_tokens: 10, total_tokens: 110 };
  const toolCall = call && { id: `call_${i}`, type: "function", function: { name: call.name, arguments: JSON.stringify(call.args) } };
  if (!stream) {
    const message = toolCall ? { role: "assistant", content: null, tool_calls: [toolCall] } : { role: "assistant", content };
    return Response.json({ id, object: "chat.completion", created, model: "check", choices: [{ index: 0, message, finish_reason: toolCall ? "tool_calls" : "stop" }], usage });
  }
  const chunk = (delta: unknown, finish: string | null) =>
    `data: ${JSON.stringify({ id, object: "chat.completion.chunk", created, model: "check", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`;
  const parts = toolCall
    ? [
        chunk({ role: "assistant", tool_calls: [{ ...toolCall, index: 0, function: { name: toolCall.function.name, arguments: "" } }] }, null),
        chunk({ tool_calls: [{ index: 0, function: { arguments: toolCall.function.arguments } }] }, null),
        chunk({}, "tool_calls"),
      ]
    : [chunk({ role: "assistant", content }, null), chunk({}, "stop")];
  parts.push(`data: ${JSON.stringify({ id, object: "chat.completion.chunk", created, model: "check", choices: [], usage })}\n\n`, "data: [DONE]\n\n");
  return new Response(parts.join(""), { headers: { "content-type": "text/event-stream" } });
}
