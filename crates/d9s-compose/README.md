# d9s-compose

Run the host's Docker Compose CLI from Rust: typed query results and streaming, cancellable commands.

`d9s-compose` powers the Compose features of [d9s](https://github.com/Ludr/d9s), but has no TUI dependencies and can be used on its own.

- **Uses real Compose.** Commands run through the installed `docker compose` plugin (or a standalone `docker-compose` v2), so behaviour matches the CLI exactly.
- **Typed queries.** `ls`, `ps` and `config` are parsed from `--format json`. Both `ps` output shapes (newline-delimited and array) are handled.
- **Streaming.** `up`, `down`, `pull`, `build`, `start`, `stop` and `restart` stream stdout and stderr line by line, and can be cancelled.
- **Any engine.** A `Target` selects the project and the Docker engine, through `DOCKER_CONTEXT` or `DOCKER_HOST`, without touching your Docker config.

## Requirements

You need the Docker CLI with the Compose v2+ plugin, or a standalone `docker-compose` v2+ binary, on `PATH`. Compose v1 is not supported.

## Example

```rust,no_run
use d9s_compose::{Compose, Target, UpOptions};

# async fn demo() -> Result<(), d9s_compose::Error> {
let compose = Compose::detect().await?;
let target = Target::new()
    .docker_context("colima")
    .project_name("shop")
    .file("/p/shop/compose.yaml");

let mut run = compose.up(&target, &UpOptions { detach: true, ..Default::default() })?;
while let Some(line) = run.next_line().await {
    println!("{}", line.text);
}
run.wait().await?;
# Ok(())
# }
```

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/Ludr/d9s/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/Ludr/d9s/blob/main/LICENSE-MIT), at your option.
