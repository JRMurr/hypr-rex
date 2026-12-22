# Other hosts

The daemon also shows the sessions of every host in the server's `hosts.list` (`rex hosts add`),
named `label @ host`. `rextile new --host` and the menu create sessions on a host; new tabs go
to their session's host. A session whose blocks the server runs on one host (`rex new --host`)
is named with that host too, and its new tabs and splits run there. Endpoints take `rex -S` forms: a socket path, `https://`, `wss://` or a bare
`host[:port]` for TLS (a tailnet address), `http://` or `ws://` for plain TCP. When Rex or a host
goes away, its windows stay, titled `[disconnected]`, and come back with it; what is typed
meanwhile is dropped.

## `rex open`

A pane answers `rex open` (and `$BROWSER`) itself, opening with `xdg-open` on this machine. From
another host's pane it forwards a `localhost` link's port here first (another port if that one's
taken; the forward lasts until the daemon stops), forwards a sign-in's return port until the
program stops listening on it, and copies a file to a new folder in `/tmp` before opening the
copy. Other hosts can open only `http`, `https` and `mailto` links. A tab never shown in rextile
has no pane, so `rex open` there still needs the Rex app.
