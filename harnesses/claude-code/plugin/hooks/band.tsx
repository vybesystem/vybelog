// The band above the prompt (docs/09 §6): `vybelog ● ?2 ⚑1 ✕1 OW14 heavy · track x`,
// the items the settings choose, and a button that opens the pane. It draws what
// the live code put in $.state, and nothing while Claude Code shows a survey there
// or nothing is chosen to show.

import type { On } from "claude-code";
import { atom, read } from "claude-code";

import { ended } from "./live";
import { openPane } from "./pane";
import { EMPTY_BAND } from "./state";
import type { VybelogTone } from "../types";

const band = atom({ plugin: "vybelog", key: "band" } as const, EMPTY_BAND, { shape: "band-1" });

/** A tone as a theme colour. */
export const COLOR: Record<VybelogTone, string> = {
  text: "text",
  muted: "subtle",
  error: "error",
  warning: "warning",
  success: "success",
  accent: "suggestion",
};

export function bandHooks(on: On) {
  on("ui.render", { component: "AbovePrompt" }, async ($, e, next) => {
    const b = await read($, band);
    if (b.quiet || (e.props as { hasSurvey?: boolean }).hasSurvey) return next(e);
    const { Box, Text, Button } = $.ui.resolve(e);
    const parts = [...(b.mark ? [b.mark] : []), ...b.items];
    return (
      <Box flexDirection="row" gap={1}>
        <Text dimColor>vybelog</Text>
        {parts.map((p) => (
          <Text color={COLOR[p.color]}>{p.text}</Text>
        ))}
        {b.problems > 0 ? <Text color="warning">{`settings ✕${b.problems}`}</Text> : null}
        {b.track ? <Text dimColor>{`· track ${b.track}`}</Text> : null}
        <Button key="open" hotkey="o" plain label="open" onPress={() => void openPane($).catch(ended)} />
      </Box>
    );
  });
}
