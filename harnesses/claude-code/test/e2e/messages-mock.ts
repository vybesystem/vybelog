// A scripted model speaking Anthropic's Messages API, for the end-to-end tests:
// Claude Code runs against it through ANTHROPIC_BASE_URL with a dummy key, so
// no test makes a paid call. Each scenario is keyed by a marker in the turn's
// last user text, and steps through its script by how many tool results have
// come back since that text. Every request is kept, system text and tool list
// included, so a test can see what each session was told.

export interface Call {
  tool: RegExp;
  input: Record<string, unknown>;
}
export type Step = Call | string;

export interface Seen {
  /** The turn's last user text: what the person, or a plugin, said. */
  user: string;
  system: string;
  tools: string[];
  /** Tool results since `user`. */
  answered: number;
  /** The text of the last tool result the request carries, if any. */
  lastTool?: string;
  /** Every message's text, as one string. */
  all: string;
  model: string;
}

type Block = { type: string; text?: string; content?: unknown; name?: string; input?: unknown; tool_use_id?: string };
type Msg = { role: string; content: string | Block[] };
type Tool = { name: string; input_schema?: { required?: string[] } };
type Body = { model?: string; system?: string | Block[]; messages?: Msg[]; tools?: Tool[]; stream?: boolean };

const blocks = (c: string | Block[] | undefined): Block[] => (typeof c === "string" ? [{ type: "text", text: c }] : (c ?? []));
const textOf = (c: unknown): string =>
  typeof c === "string"
    ? c
    : Array.isArray(c)
      ? c.map((b: Block) => (b.type === "text" ? (b.text ?? "") : b.type === "tool_result" ? textOf(b.content) : "")).join("\n")
      : "";
/** Claude Code's own reminders ride in user messages; they are not what was said. */
const said = (b: Block) => b.type === "text" && !/^\s*<system-reminder>/.test(b.text ?? "");

export function startMock(port: number, scripts: Record<string, Step[]>) {
  const seen: Seen[] = [];
  const server = Bun.serve({
    port,
    hostname: "127.0.0.1",
    idleTimeout: 0,
    async fetch(req) {
      const url = new URL(req.url);
      if (req.method === "POST" && url.pathname.endsWith("/messages/count_tokens")) return Response.json({ input_tokens: 100 });
      if (req.method !== "POST" || !url.pathname.endsWith("/messages")) return new Response("{}", { status: 404 });
      const body = (await req.json()) as Body;
      const msgs = body.messages ?? [];
      const tools = body.tools ?? [];
      const lastUser = msgs.map((m) => m.role === "user" && blocks(m.content).some(said)).lastIndexOf(true);
      const user = blocks(msgs[lastUser]?.content)
        .filter(said)
        .map((b) => b.text)
        .join("\n");
      const results = msgs.slice(lastUser + 1).flatMap((m) => blocks(m.content).filter((b) => b.type === "tool_result"));
      const last = results.at(-1);
      seen.push({
        user,
        system: textOf(blocks(body.system)),
        tools: tools.map((t) => t.name),
        answered: results.length,
        lastTool: last ? textOf(last.content) : undefined,
        all: msgs.map((m) => `[${m.role}] ${textOf(blocks(m.content))}`).join("\n"),
        model: body.model ?? "",
      });

      let step: Step = "hello from the mock";
      const marker = Object.keys(scripts).find((k) => user.includes(k));
      if (marker && tools.length) step = scripts[marker]![results.length] ?? `done: ${marker}`;
      else if (!tools.length) step = "mock title";

      let call: { name: string; input: Record<string, unknown> } | undefined;
      if (typeof step !== "string") {
        const want = step;
        const t = tools.find((x) => want.tool.test(x.name));
        if (t) call = { name: t.name, input: { ...defaultsFor(t), ...want.input } };
        else step = `no tool ${want.tool} among ${tools.map((x) => x.name).join(",")}`;
      }
      return respond(body.stream === true, seen.length, body.model ?? "mock", call, typeof step === "string" ? step : "");
    },
  });
  return { seen, stop: () => server.stop(true) };
}

/** Required arguments the script did not give, filled with a placeholder. */
function defaultsFor(t: Tool): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of t.input_schema?.required ?? []) out[key] = "e2e";
  return out;
}

function respond(stream: boolean, i: number, model: string, call: { name: string; input: Record<string, unknown> } | undefined, text: string) {
  const id = `msg_mock_${i}`;
  const usage = { input_tokens: 100, output_tokens: 10, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 };
  const block = call ? { type: "tool_use", id: `toolu_mock_${i}`, name: call.name, input: call.input } : { type: "text", text };
  const stop_reason = call ? "tool_use" : "end_turn";
  if (!stream) {
    return Response.json({ id, type: "message", role: "assistant", model, content: [block], stop_reason, stop_sequence: null, usage });
  }
  const ev = (type: string, data: Record<string, unknown>) => `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`;
  const parts = [
    ev("message_start", { message: { id, type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null, usage: { ...usage, output_tokens: 1 } } }),
    call
      ? ev("content_block_start", { index: 0, content_block: { type: "tool_use", id: (block as { id: string }).id, name: call.name, input: {} } })
      : ev("content_block_start", { index: 0, content_block: { type: "text", text: "" } }),
    call
      ? ev("content_block_delta", { index: 0, delta: { type: "input_json_delta", partial_json: JSON.stringify(call.input) } })
      : ev("content_block_delta", { index: 0, delta: { type: "text_delta", text } }),
    ev("content_block_stop", { index: 0 }),
    ev("message_delta", { delta: { stop_reason, stop_sequence: null }, usage: { output_tokens: 10 } }),
    ev("message_stop", {}),
  ];
  return new Response(parts.join(""), { headers: { "content-type": "text/event-stream" } });
}
