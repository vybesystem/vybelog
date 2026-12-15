// opencode's TUI driven in a private tmux, for the e2e tests: a server on a
// socket of its own, one session, and waits on what the screen shows. Each
// helper is a bound function, so a test can take the ones it uses.

// Looked up first: spawning a program that is not on PATH throws, and this runs on import, under the skipped suites too.
export const hasTmux = Bun.which("tmux") !== null && Bun.spawnSync(["tmux", "-V"]).exitCode === 0;

export class Tmux {
  constructor(
    readonly socket: string,
    readonly session: string,
  ) {}

  run = async (...args: string[]): Promise<string> => {
    const p = Bun.spawn(["tmux", "-L", this.socket, ...args], { stdout: "pipe", stderr: "pipe" });
    const [out] = await Promise.all([new Response(p.stdout).text(), p.exited]);
    return out;
  };

  /** Run `command` in `cwd` with `env` added, on a terminal of 160 × 45. */
  start = (command: string, cwd: string, env: Record<string, string>) => {
    const exports = Object.entries(env)
      .map(([k, v]) => `${k}='${v}'`)
      .join(" ");
    return this.run("new-session", "-d", "-s", this.session, "-x", "160", "-y", "45", "-c", cwd, `env ${exports} ${command}`);
  };

  screen = () => this.run("capture-pane", "-p", "-t", this.session);

  /** Wait until `text` is on screen (or, with `gone`, is not); fail showing the screen. */
  until = async (text: string | RegExp, { ms = 15_000, gone = false } = {}): Promise<string> => {
    const end = Date.now() + ms;
    let s = "";
    while (Date.now() < end) {
      s = await this.screen();
      const has = typeof text === "string" ? s.includes(text) : text.test(s);
      if (has !== gone) return s;
      await Bun.sleep(200);
    }
    throw new Error(`${gone ? "still" : "never"} on screen: ${text}\n----\n${s}\n----`);
  };

  keys = async (...k: string[]) => {
    await this.run("send-keys", "-t", this.session, ...k);
    await Bun.sleep(500);
  };

  /** Text typed into whatever has the keys, as typed, then Enter if asked. */
  type = async (text: string, enter = false) => {
    await this.run("send-keys", "-t", this.session, "-l", text);
    await Bun.sleep(700);
    if (enter) await this.keys("Enter");
  };

  resize = (width: number, height: number) => this.run("resize-window", "-t", this.session, "-x", String(width), "-y", String(height));

  kill = () => this.run("kill-server");
}
