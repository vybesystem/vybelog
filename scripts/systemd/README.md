# Autostart

Optional. Autostart is provided as two systemd **user** units — no root, no container, and nothing that outlives a logout you
did not ask for.

The quickest route is `scripts/install.sh --autostart`, which does everything
below. By hand:

```sh
mkdir -p ~/.config/systemd/user
cp scripts/systemd/vybelog-*.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now vybelog-dolt.service
systemctl --user enable --now vybelog-mcp.service   # only if vybelog-mcp is installed
```

Check and stop:

```sh
systemctl --user status vybelog-dolt vybelog-mcp
journalctl --user -u vybelog-mcp -f
systemctl --user disable --now vybelog-dolt vybelog-mcp
```

`vybelog-mcp.service` waits for Dolt's port to accept before starting, rather
than relying on `After=` alone -- `After=` orders against fork/exec, and
`vybelog-mcp` connects to Dolt before it binds, so a cold boot would otherwise
leave the endpoint refusing connections for the first several seconds.

To survive logout (so a background agent session keeps the graph available):

```sh
loginctl enable-linger "$USER"
```

Without units, `./scripts/dolt-bootstrap.sh start` does the same thing for one
session.
