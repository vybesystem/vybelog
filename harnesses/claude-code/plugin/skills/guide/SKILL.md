---
name: guide
description: How to work with vybelog, this machine's shared graph memory - resume a track, ask a question and wait for its answer, end a step with a handoff, record owed work, and take shared machine resources (locks, CPUs, memory) without starving other agents. Read before your first vybelog write, and whenever a task names a track.
---

# Working with vybelog

vybelog is the shared memory of every agent on this machine: what was decided, what was found, what is still
open, and what replaced what. Its tools are `mcp__vybelog__recall`, `mcp__vybelog__remember`, `mcp__vybelog__link`,
`mcp__vybelog__hold` and `mcp__vybelog__branch`. Your writes are attributed to you automatically: do not pass `agent`.

## Before you start

- If your task names a track, your first call is `mcp__vybelog__recall(query="resume", track=...)`: the track's
  brief, its last handoff, its open questions and their answers, its owed work, and what is held or running
  for it.
- If your task cites a node id (`dec-...`, `clm-...`, `qst-...`, `OW-<n>`), read it with
  `mcp__vybelog__recall(query="node", node_id=...)` before relying on it.
- To see what is already settled about something: `mcp__vybelog__recall(query="believe", subject=...)`.

## Recording

- Open every node with its point, in one sentence of at most 25 words; the detail follows. People triage and
  find their way by the first line alone: lists, cards and notices cut a node to one row.
- A finding is a claim, and it must name the configuration it holds under: the repository, the branch and
  the commit (`config_name` and `config_values`). Give `n`, `sigma` and `method` when you measured it.
- A choice is a decision, with its rationale.
- When a belief changes, write the new node and link it `supersedes` the old one, with the reason. Nothing
  is deleted.
- Never write clock times into node text: the server records when each node was written.
- Cite a node id only from the write that returned it.

## Questions

When you need a decision that is not yours, write it with `mcp__vybelog__remember(kind="question", ...)`, opening
with the ask itself before its context, and carry on with your own recommendation. Before you rely on it, call `mcp__vybelog__recall(query="await_answer", node_id=...)`;
one call waits up to 50 s, so call again to wait longer. When you go idle with a question open, you may be woken
with a message naming its answer.

## Ending a step

End every step with `mcp__vybelog__remember(kind="handoff", track=...)`: what is done, the commits, the very next
action under a `## next` line, and what you leave running. Write it before you stop for any reason, including your
quota. `resume` quotes the `## next` section first when the whole handoff does not fit, and the interfaces show its
first line as the track's next step:

```
## next
Run the e2e suite on the merged branch, then hand back.
```

## Owed work

A gap or stopgap that no running step will do is owed work: `mcp__vybelog__remember(kind="owed", ...)`, naming the
repositories it touches in `config_values` (`areas`) and, for a stopgap, the trigger that ends it. Its text opens
with what to do, in at most 20 words ("Drop the generator shim in crate-a once it emits the field."), then why.

## Shared machine resources

- A CPU-heavy step that is one command takes its locks for exactly that command:
  `vybelog lock run --lock cpu=2..8 --lock memory=8 --expect 15 --purpose "..." -- <command>`.
- A step that is not one command takes them with `mcp__vybelog__hold(action="acquire", name="cpu", weight=4, ...)`
  and releases them with `mcp__vybelog__hold(action="release", name=...)` the moment the step ends.
- `heavy` is only for a timed run that needs a quiet machine.
- Anything you leave running between steps (a server, an emulator) is recorded with
  `mcp__vybelog__hold(action="register", port=...)`, not held under a lock.
- What you hold is released when your session ends, but release it yourself when the step ends: others wait.

## Directives

A block or a line starting `DIRECTIVE` is an instruction addressed to your track. Follow it.
