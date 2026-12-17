# Contributing

Thanks for helping! A few rules keep this safe and maintainable.

## Safety first

This software moves machines and fires lasers. Any change that can send a command to a controller must:

- go through the pure `app` state machine and come with a host test (see `crates/app/src/tests.rs`);
- keep the rules in [ADR 6](docs/adr/0006-safety-model.md): the confirm gestures, never sending M3/M4/S from manual control, PWR as an instant feed hold, and no resend after a reconnect;
- be tested against `tools/fake-fluidnc` or `cargo run -p sim` before it goes near a real machine.

Read-only commands (`?`, `$I`, file listings) are fine for exploring a real controller. Anything that moves the machine needs the machine owner's explicit consent.

## Workflow

```sh
tools/fetch-imports.sh               # once after cloning
cargo fmt                            # not --all: that would also format build/imports
cargo clippy --all-targets -- -D warnings
cargo test
. ~/export-esp.sh && laze -C firmware build -b m5stickc-plus2   # firmware still builds
```

CI runs the same steps.

- Keep `crates/*` hardware-free and `no_std`. Put protocol logic in `fluidnc-proto` or `session`, screen behaviour in `app`, drawing in `ui`. Firmware tasks should only move bytes and drive peripherals.
- RAM is tight ([ADR 7](docs/adr/0007-testability-split.md)). Put large buffers and futures on the heap in firmware tasks, and check the `stats:` log line (executor stack headroom, free heap) on the device.
- New controller quirks belong in `docs/protocol-notes.md`, with a test built from the captured lines. Anonymise IP and MAC addresses.
- Significant design changes get a short ADR in `docs/adr/`.

## On the device

`tools/devctl.py <elf> --keys "w3000 a w500 s"` presses buttons through the USB debug console and saves screenshots to `target/device-shots/`. Attach screenshots to UI pull requests.
