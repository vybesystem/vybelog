# Security

## Trust model

vybelog is built for one machine and one user.

- The MCP server and the Dolt server listen on **loopback only** (127.0.0.1) and have no authentication.
- Agent names are **attribution, not authentication**. Every local process that can reach the port can write as
  any agent, name any track and take any lock. The names make the record readable; they do not make it
  trustworthy against a hostile process on the same machine.
- The graph owns history, not truth: git, the filesystem and the device own truth, so nothing here should be
  relied on as an access-control decision.

## Do not expose it

**Do not bind the server beyond loopback**, forward its port, put it behind a reverse proxy or run it on a shared
host with untrusted local users. Doing so gives anyone who can reach it the ability to write to, and read
everything in, the graph, and to take and release locks. The shipped systemd units bind to 127.0.0.1 on purpose.

## Reporting a vulnerability

Please open a **confidential issue** on the project's GitLab page
(<https://gitlab.com/vybesystem/vybelog>), marking it confidential when you create it. Say what you found, how to
reproduce it and what you expect it to affect. Please do not open a public issue for something exploitable before
it is fixed.
