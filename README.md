# "Some pig!"

Somepig is a web server that's optimized for working on static sites.
It's deliberately opinionated and exposes minimal configuration.

## Features

- **Uses battle-tested libraries** like Axum and Tokio.
  Somepig reuses the HTTP logic from these libraries.

- **Capability-based file lookup.**
  Uses [cap-std] to only serve files in the specified directory, eliminating path traversal attacks while still allowing symlinks.

- **Hot reload** with filesystem watching.

- **Opens web browser automatically.**

[cap-std]: https://github.com/cap-std/cap-std

## Non-features

- **No TLS support.**
  To forward over the public Internet, use a VPN.

## Usage

```sh
somepig [--public] DIRECTORY
```

Binds to `localhost` under an arbitrary port and serves files under `DIRECTORY`.
If `--public` is provided, binds to the wildcard interface instead.

Hot reload and browser opening are enabled by default and cannot be disabled.
