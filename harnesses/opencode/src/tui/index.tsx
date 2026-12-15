/** @jsxImportSource @opentui/solid */
// vybelog's opencode plugin, TUI part (docs/08 §7): the status item, the sidebar,
// the views, the graph explorer as a route and as the session panel, the node
// finder, the settings screen, and notifications. Everything it shows it reads
// from vybelog's JSON API, and everything it writes goes through it; it uses
// OpenTUI's own elements, none of opencode's.

import { appendFileSync } from "node:fs";

import type { Plugin } from "@opencode/plugin/tui";
import type { Destination, PanelInput } from "@opencode/plugin/tui/context";
import { useTerminalDimensions } from "@opentui/solid";
import { createEffect, createSignal, type JSX, onCleanup, Show } from "solid-js";

import type { MachineDto, ResourcesDto } from "@vybelog/harness/api";
import { Api } from "@vybelog/harness/api-client";
import { machineNotices, nodeNotices, Notifier } from "@vybelog/harness/model/notify";
import type { Lens } from "@vybelog/harness/model/explorer";
import type { ViewName } from "@vybelog/harness/model/views";
import { agentName, descriptionOf, slug } from "@vybelog/harness/names";
import { loadSettings, saveSettings } from "@vybelog/harness/settings-file";

import { cli, projectName } from "../cli";
import { mergeBranch } from "./actions";
import { nodeCards } from "./card";
import { type Env, EnvContext, paletteOf } from "./env";
import { ExplorerView, NARROW } from "./explorer/view";
import { Explorer } from "./explorer/state";
import { Finder } from "./finder/finder";
import { ACTIONS, BINDINGS, KeyHub, keysOf } from "./keys";
import { LiveHub } from "./live";
import { SettingsScreen } from "./settings/screen";
import { Sidebar } from "./sidebar";
import { StatusItem } from "./status";
import { ViewsScreen } from "./views/screen";

export const ROUTE = { views: "vybelog.views", explore: "vybelog.explore", settings: "vybelog.settings" } as const;
export const PANEL = "vybelog.explorer";

/** A line to `$VYBELOG_TUI_DEBUG`, when it names a file. */
function debug(line: string) {
  const to = process.env.VYBELOG_TUI_DEBUG;
  if (to) appendFileSync(to, `${new Date().toISOString()} ${line}\n`);
}

const plugin: Plugin.Definition = {
  id: "vybelog.tui",
  async setup(ctx) {
    let settings = loadSettings().settings;
    const api = new Api(settings.connection.server);
    const dir = ctx.location?.directory ?? process.cwd();
    const project = settings.scope.all_projects
      ? undefined
      : settings.scope.project || (await projectName(cli(settings.connection.vybelog_bin), dir));

    const live = new LiveHub();
    const keys = new KeyHub();
    const routeEx = new Explorer(undefined, settings.interface.lens as Lens);
    const panelEx = new Explorer(undefined, settings.interface.lens as Lens);
    // Where the person was before the interface's route, to go back to.
    let from: Destination = { type: "home" };
    const [panelFocus, setPanelFocus] = createSignal(false);
    // Whether the dialog open is the finder: the only dialog whose keys are ours.
    const [finderOpen, setFinderOpen] = createSignal(false);
    const [view, setView] = createSignal<ViewName>(settings.interface.default_view as ViewName);

    const ours = () => {
      const r = ctx.ui.router.current();
      return r.type === "plugin" && r.name.startsWith("vybelog.");
    };
    const navigate = (name: string, data?: Record<string, unknown>) => {
      // A copy: the router's current route is a live object, changed by navigating.
      if (!ours()) from = JSON.parse(JSON.stringify(ctx.ui.router.current())) as Destination;
      ctx.ui.router.navigate({ type: "plugin", name, data });
    };
    const panelFocused = () => ctx.ui.panel.current()?.name === PANEL && panelFocus();

    const env: Env = {
      api,
      project: () => project,
      settings: () => settings,
      palette: paletteOf(ctx.theme),
      live,
      keys,
      home: () => env.views(),
      views: (v) => {
        setView((v ?? settings.interface.default_view) as ViewName);
        navigate(ROUTE.views);
      },
      open: (id) => {
        if (panelFocused()) return panelEx.go(id);
        routeEx.go(id);
        navigate(ROUTE.explore, { focus: id });
      },
      find: (initial) => {
        const close = () => {
          setFinderOpen(false);
          ctx.ui.dialog.clear();
        };
        setFinderOpen(true);
        ctx.ui.dialog.show(
          provide(() => (
            <Finder
              initial={initial}
              width={Math.min(100, ctx.renderer.width - 8)}
              height={Math.min(24, ctx.renderer.height - 6)}
              onPick={(id) => {
                close();
                env.open(id);
              }}
              onBack={close}
            />
          )),
          () => setFinderOpen(false),
        );
      },
      openSettings: () => navigate(ROUTE.settings),
      leave: () => {
        debug(`leave to ${JSON.stringify(from)} from ${JSON.stringify(ctx.ui.router.current())}`);
        ctx.ui.router.navigate(from);
      },
      toast: (message, variant = "info") => ctx.ui.toast.show({ title: "vybelog", message, variant }),
      prompt: (title, value, description) => ctx.ui.dialog.prompt({ title, value, description }),
      confirm: async (title, message) => (await ctx.ui.dialog.confirm({ title, message })) === true,
      choose: (title, options) => ctx.ui.dialog.select({ title, options }),
      person: () => settings.identity.name || process.env.USER || "person",
      copy: (text) => ctx.renderer.copyToClipboardOSC52(text),
      inform: (title, message) => ctx.ui.dialog.alert({ title, message }),
      loadSettings: () => {
        const l = loadSettings();
        settings = l.settings;
        return l;
      },
      saveSettings: (changes) => saveSettings(changes),
      now: () => Date.now(),
    };

    function provide(render: () => JSX.Element): () => JSX.Element {
      return () => <EnvContext.Provider value={env}>{render()}</EnvContext.Provider>;
    }

    /** The agent a session is to vybelog, as the server part names it (docs/08 §3.2). */
    const agentOf = (sessionID: string): string => {
      const info = ctx.data.session.get(sessionID);
      const role = info?.parentID ? slug(descriptionOf(info.title) ?? "") || "subagent" : "main";
      return agentName(role, sessionID);
    };

    ctx.ui.router.register({
      name: ROUTE.views,
      render: provide(() => {
        const size = useTerminalDimensions();
        return <ViewsScreen view={view} setView={setView} width={size().width} height={size().height - 2} onLeave={env.leave} />;
      }),
    });
    ctx.ui.router.register({
      name: ROUTE.explore,
      render: provide(() => {
        const size = useTerminalDimensions();
        return <ExplorerView ex={routeEx} width={size().width} height={size().height - 2} onLeave={env.leave} />;
      }),
    });
    ctx.ui.router.register({
      name: ROUTE.settings,
      render: provide(() => {
        const size = useTerminalDimensions();
        return <SettingsScreen width={size().width} height={size().height - 2} onLeave={env.leave} />;
      }),
    });

    // One status item on each screen: the home screen's footer, or a session's prompt.
    ctx.ui.slot({ append: "home.footer.status", render: provide(() => <StatusItem />) });
    ctx.ui.slot({
      append: "prompt.footer.status",
      render: (p) =>
        provide(() => (
          <Show when={p.sessionID}>
            <StatusItem agent={agentOf(p.sessionID!)} />
          </Show>
        ))(),
    });
    ctx.ui.slot({
      append: "sidebar.content",
      render: (p) => provide(() => (settings.ambient.sidebar ? <Sidebar agent={agentOf(p.sessionID)} /> : null))(),
    });
    function PanelExplorer(props: { input: PanelInput }) {
      const size = useTerminalDimensions();
      createEffect(() => setPanelFocus(props.input.focused));
      onCleanup(() => setPanelFocus(false));
      return (
        <ExplorerView
          ex={panelEx}
          width={props.input.width}
          height={size().height - 4}
          takesKeys={() => props.input.focused}
          onLeave={() => ctx.ui.panel.close()}
        />
      );
    }
    ctx.ui.slot({
      append: "session.panel",
      render: (p) =>
        provide(() => (
          <Show when={p.name === PANEL}>
            <PanelExplorer input={p} />
          </Show>
        ))(),
    });

    const openPanel = (id?: string) => {
      if (id) panelEx.go(id);
      // A narrow terminal has no room beside the chat: the panel takes it all.
      const presentation = ctx.renderer.width < NARROW + 40 ? "fullscreen" : "panel";
      if (!ctx.ui.panel.open(PANEL, { presentation })) env.open(id ?? panelEx.current() ?? "");
    };
    /** What follows a slash command's name, if anything. */
    const argOf = (input: string | undefined, name: string) =>
      (input ?? "").replace(new RegExp(`^\\s*/?${name}\\b`), "").trim() || undefined;

    ctx.keymap.layer(() => ({
      mode: "global",
      priority: 10,
      commands: [
        {
          id: "vybelog.open",
          title: "vybelog: explore",
          description: "The graph explorer; with an id, at that node",
          group: "vybelog",
          palette: true,
          slash: { name: "vybelog", arguments: true },
          run: (input) => {
            const arg = argOf(input, "vybelog");
            // A whole id or an OW- number opens at it; anything else is looked for.
            if (!arg) env.views();
            else if (/^[a-z]{3}-[0-9a-f]{12}$|^ow-\d+$/i.test(arg)) env.open(arg);
            else env.find(arg);
          },
        },
        {
          id: "vybelog.panel",
          title: "vybelog: explore beside the chat",
          description: "The graph explorer as the session panel",
          group: "vybelog",
          palette: true,
          slash: { name: "vybelog-panel", arguments: true },
          run: (input) => openPanel(argOf(input, "vybelog-panel")),
        },
        {
          id: "vybelog.find",
          title: "vybelog: find a node",
          description: "By id or its start, by OW- number, or by words",
          group: "vybelog",
          palette: true,
          slash: { name: "vybelog-find" },
          run: () => env.find(),
        },
        {
          id: "vybelog.settings",
          title: "vybelog: settings",
          description: "vybelog's settings, and the compute resources in force",
          group: "vybelog",
          palette: true,
          slash: { name: "vybelog-settings" },
          run: () => env.openSettings(),
        },
        {
          id: "vybelog.merge",
          title: "vybelog: merge a branch into main",
          description: "The branch tool's merge, offered when the settings' advanced.branch_merge is on",
          group: "vybelog",
          palette: true,
          enabled: () => settings.advanced.branch_merge,
          run: () => mergeBranch(env),
        },
      ],
    }));

    // The keys inside the interface (docs/08 §7.4): live only while one of its
    // screens takes them, so nothing of opencode's is shadowed anywhere else. A
    // route's or the panel's are opencode's `base` mode, so that any dialog over
    // them, the command palette too, keeps its keys; the finder's are the `modal`
    // mode's, and only while the dialog open is the finder.
    const layer = (mode: "base" | "modal", prefix: string, when: () => boolean) =>
      ctx.keymap.layer(() => ({
        mode,
        priority: 50,
        enabled: () => keys.active() && when(),
        commands: ACTIONS.map((a) => {
          const bind = keysOf(a, keys.typing()).join(",");
          return {
            id: `${prefix}.${a}`,
            title: `vybelog: ${BINDINGS[a].title}`,
            group: "vybelog",
            bind: bind || false,
            run: () => {
              const used = keys.dispatch(a);
              debug(`key ${a} (${bind}) in mode ${ctx.keymap.mode.current()}: ${used ? "used" : "passed on"}`);
              return used ? undefined : false;
            },
          };
        }),
      }));
    layer("base", "vybelog.key", () => !finderOpen());
    layer("modal", "vybelog.finder", finderOpen);

    // Notifications (docs/08 §7.1): the events chosen in settings, each told once,
    // in a toast, and on the desktop while the terminal is not focused.
    const notifier = new Notifier(
      () => settings.notify.events,
      (n) => {
        ctx.ui.toast.show({ title: `vybelog: ${n.title}`, message: n.message, variant: "info" });
        if (settings.notify.desktop_when_unfocused)
          void ctx.attention.notify({ title: `vybelog: ${n.title}`, message: n.message, notification: { when: "blurred" } });
      },
    );
    const me = { person: env.person(), asked: new Set<string>() };
    live.onNode((e) => notifier.events(nodeNotices(e, me)));
    const MACHINE = ["hold-overdue", "hold-idle", "queue-wait", "heat-gate", "orphaned"];
    live.onBump(async () => {
      const chosen = settings.notify.events;
      if (!chosen.some((k) => MACHINE.includes(k))) return;
      const m = await api.get<MachineDto>("/machine");
      if (!m) return;
      const cpu = chosen.includes("heat-gate") ? (await api.get<ResourcesDto>("/resources"))?.cpu : undefined;
      notifier.machine(machineNotices(m, cpu, Date.now(), settings.notify.queue_wait_min));
    });

    // A fenced `vybelog` block in chat, drawn as live node cards (docs/08 §7.5).
    const unregister = ctx.markdown.registerCodeBlockRenderer("vybelog", nodeCards(ctx.renderer, env));

    const stop = live.start(api, { project });
    return () => {
      unregister();
      stop();
    };
  },
};

export default plugin;
