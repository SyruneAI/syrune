# Contributing

Thanks for looking. A few things about this project are worth knowing before you
spend time on a pull request.

## The most useful thing you can send

**A bug report with a reproduction.** Especially:

- A tool call that did something surprising (the model's tool *selection* is the
  known weak point — see below)
- A path that got out of the project folder
- A crash, with what you typed

"Tool calling is unreliable" is already known and measured. A specific input
that produces a specific wrong call is much more useful.

## Known limitations — please don't report these

They are real, they are documented, and repeating them costs time:

| Limitation | Status |
|---|---|
| The local model calls a tool for essentially every message, including "Hello" | Measured: 5/5 greetings mishandled, across four prompt variants. Needs training data with negative examples, not a code change. |
| Terminal-style tasks did not improve over the base model | Published on the model card: 3/8 on both. |
| The app appends a `Trade-off:` sentence to code answers | Persona prompt leaking into task answers. On the list. |
| Builds are unsigned | Needs an Apple Developer certificate. |

## Getting set up

```bash
npm install
npm run tauri dev        # runs the frontend and the Rust core together
```

Requirements: Node 20+, Rust 1.77+, and platform build dependencies for Tauri
(see the [Tauri prerequisites](https://tauri.app/start/prerequisites/)).

## Before you open a pull request

```bash
cargo test --manifest-path src-tauri/Cargo.toml    # must stay green
npx tsc --noEmit                                    # types must be clean
```

`cargo test` covers the security rules in `SECURITY.md`. If your change touches
`src-tauri/src/tools/`, read that file first — the tests there are the
specification.

## How the code is laid out

```
src/                     frontend — renders, holds no keys, touches no files
  api.ts                 the entire IPC surface, in one place
  main.ts                app shell and the agent loop
  prompts.ts             built-in system prompts

src-tauri/src/
  lib.rs                 Tauri commands; the trust boundary
  providers/             one module per API shape
    local_tools.rs       GBNF grammar + the protocol parser
  tools/                 filesystem, shell, web — the dangerous half
  store.rs               conversations and settings on disk
  secrets.rs             OS keychain
  local.rs               llama.cpp runner management
```

Two conventions that are load-bearing:

**Comments explain why, not what.** Most of the non-obvious code here exists
because something failed first. Those reasons are written down at the point of
the fix — please keep that up. A future reader needs to know that `ws` was
removed from the grammar because it let the model stall, not just that it is
absent.

**The frontend never gets authority.** If you find yourself wanting to give it a
key or a path, the answer is a new Rust command that decides whether the intent
is allowed.

## Style

- Rust: `cargo fmt` and `cargo clippy` clean.
- TypeScript: `strict` is on, and `noUnusedLocals` will fail the build.
- Commits: one logical change each. The message should say why.

No CLA. Contributions are Apache-2.0, same as the project.
