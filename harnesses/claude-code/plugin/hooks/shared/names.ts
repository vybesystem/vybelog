// Who an opencode session is to vybelog (docs/08 §3.2): `<role>@<session id>`.
// A main session's role is `main`; a child session's is the description it was
// spawned with, written as vybelog writes every role, its slug, so that a brief's
// `spawn:` binds it to its track as a Claude Code subagent's description does. The
// whole description is kept apart, for what matches by description: the step's
// outcome and the subagent text. The server's lock release matches holdings by the
// part after the last `@`, which a slug never holds.

/** As vybelog-graph's `hook::ROLE_MAX`. */
const ROLE_MAX = 60;

/**
 * A role as it appears in a name, as vybelog-graph's `hook::slug` writes it:
 * lowercase ASCII letters and digits, every run of anything else folded to one
 * `-`, cut at a word to 60 characters.
 */
export function slug(text: string): string {
  let out = "";
  for (const ch of text.toLowerCase()) {
    if (/^[a-z0-9]$/.test(ch)) out += ch;
    else if (out && !out.endsWith("-")) out += "-";
  }
  out = out.replace(/-+$/, "");
  if (out.length > ROLE_MAX) {
    const cut = out.slice(0, ROLE_MAX).lastIndexOf("-");
    out = out.slice(0, cut > 0 ? cut : ROLE_MAX);
  }
  return out;
}

/** A description as the spawn wrote it: whitespace runs folded, trimmed. */
export function descriptionOf(text: string | undefined): string | undefined {
  const d = (text ?? "").replace(/\s+/g, " ").trim();
  return d || undefined;
}

export function agentName(role: string, sessionID: string): string {
  return `${role}@${sessionID}`;
}

/** A model reference as `provider/model`, from whatever shape opencode gives it. */
export function modelName(model: unknown): string | undefined {
  if (typeof model === "string") return model || undefined;
  if (model && typeof model === "object") {
    const m = model as Record<string, unknown>;
    const id = (m.modelID ?? m.id ?? m.model) as string | undefined;
    const provider = (m.providerID ?? m.provider) as string | undefined;
    if (id) return provider ? `${provider}/${id}` : id;
  }
  return undefined;
}
