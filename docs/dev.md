# Arara dev

**English** · [Português (Brasil)](pt-BR/dev.md) · [All guides](README.md)

Use `arara dev` to rebuild and restart your application automatically when you save changes. After a successful build, the supervisor stops the previous instance and runs the new binary with the `serve` argument. If compilation fails, the previous version keeps serving requests. Fix the code and save to try again.

## Get started

Install the [CLI](cli.md) and change to the project directory containing `Cargo.toml`. Export the database and authentication variables. Review schema changes with `cargo run -- plan` and apply the necessary changes with `cargo run -- migrate`. The supervisor never applies migrations.

```sh
cd loja
arara dev
```

Open [Swagger UI](http://127.0.0.1:3000/docs) at the default address. To test on an isolated machine with no proxy and the server bound to loopback, run `ARARA_DEV_NO_AUTH=1 arara dev`. Press Ctrl+C to stop the supervisor and application. The application inherits environment variables from the CLI process. Restart the CLI to change the environment.

## Options

| Option | Effect |
| --- | --- |
| `--bin loja` | Selects the executable for a project with multiple binaries |
| `--watch templates` | Adds an existing file or directory to watch. Repeat the option to add more paths |
| `--debounce-ms 500` | Waits for the specified interval with no changes before starting a build. Accepts 100 to 10,000 ms. The default is 350 ms |

```sh
arara dev --bin loja --watch templates --watch ../arara/src --debounce-ms 500
```

The supervisor watches `src/` and its subdirectories, `Cargo.toml`, `build.rs`, and `.cargo/config.toml`. The example also watches the application’s templates and a local Arara checkout. If you edit the framework, verify that the project dependency points to that checkout. Changes under a `--watch` path trigger a build and process restart. Cargo decides which files need recompilation.

Every 100 ms, the CLI compares file names, sizes, and modification times. It skips `target`, `.git`, and `node_modules` directories, the CLI generator’s temporary file, and symbolic links encountered during traversal. Watch small directories and avoid files that the application writes at runtime, such as logs. The CLI reads the executable path from Cargo’s JSON output, including when you set a custom `CARGO_TARGET_DIR`.

## What happens during a restart

Try changing a limit in `src/api/produto.rs`. Update the OpenAPI field description to match the validation rule. Save the file and wait for the new PID in the terminal. Reload Swagger UI to see the change.

Replacing the process closes open connections, including WebSockets and SSE, and discards in-memory state. There is a brief gap before the new process opens the port. If startup fails, for example because a migration is pending, the API stays offline until the next change or a manual restart. Use this command for development.

## Automated test

From the Arara repository root, run `cargo test --locked -p arara-cli --test dev`. On Unix, the test starts a temporary TCP server, triggers a compilation error, and confirms that the previous version remains available. It also checks recovery, watches an additional directory, and verifies that SIGINT releases the port.
