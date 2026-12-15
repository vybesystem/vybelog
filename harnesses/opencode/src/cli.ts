// Running the vybelog CLI from the plugin, under the hooks' rules: it never
// blocks past its timeout, never throws, and a failure is silence.

export interface CliResult {
  ok: boolean;
  stdout: string;
}

export interface CliOptions {
  /** Written to the command's stdin, then closed. */
  stdin?: string;
  /** Killed after this long; default 5 s, the hooks' own bound. */
  timeoutMs?: number;
  /** The working directory. */
  cwd?: string;
}

export type Cli = (args: string[], options?: CliOptions) => Promise<CliResult>;

/** A [`Cli`] for the binary at `bin`. */
export function cli(bin: string): Cli {
  return async (args, options = {}) => {
    try {
      const child = Bun.spawn([bin, ...args], {
        cwd: options.cwd,
        stdin: options.stdin === undefined ? "ignore" : new Blob([options.stdin]),
        stdout: "pipe",
        stderr: "ignore",
      });
      const timer = setTimeout(() => child.kill(), options.timeoutMs ?? 5000);
      const [stdout, code] = await Promise.all([new Response(child.stdout).text(), child.exited]);
      clearTimeout(timer);
      return { ok: code === 0, stdout };
    } catch {
      return { ok: false, stdout: "" };
    }
  };
}

/** The project a directory maps to, as `vybelog project-name` derives it. */
export async function projectName(run: Cli, dir: string): Promise<string | undefined> {
  const out = await run(["project-name", dir], { timeoutMs: 2000 });
  const name = out.stdout.trim();
  return out.ok && name ? name : undefined;
}
