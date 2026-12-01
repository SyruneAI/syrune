<div align="center">

# Syrune

**A local-first desktop agent.** Bring your own model — OpenAI, Claude, Gemini,
OpenRouter — or run a 1.7B model on your own machine with no key and no network.

2.7 MB installer · Rust + Tauri · macOS, Windows, Linux

</div>

---

## What it is

A desktop app for writing code with a model, where the model can be either
someone else's API or a small one running on the laptop in front of you. It
streams replies, keeps reasoning in a separate collapsible channel, and can read
and write files inside a folder you choose — showing every tool call before it
runs.

It exists because "local AI" and "useful AI" are usually presented as a choice.
They do not have to be, and the gap is narrower than the marketing suggests.

## Install

Download the latest installer from
**[syrune.com/app](https://syrune.com/app)**, or from
[Releases](../../releases).

| Platform | File |
|---|---|
| macOS (Apple silicon) | `Syrune_x.y.z_aarch64.dmg` |
| macOS (Intel) | `Syrune_x.y.z_x64.dmg` |
| Windows | `Syrune_x.y.z_x64-setup.exe` |
| Linux | `Syrune_x.y.z_amd64.AppImage` / `.deb` |

> **The builds are not code-signed.** macOS will refuse to open the app on the
> first try, and Windows SmartScreen will warn. The downloaded folder contains
> instructions, and [syrune.com/app](https://syrune.com/app) explains why this
> is the case rather than hiding it. Signing needs a certificate we do not have
> yet.

## Running a model locally

The app can download and run
[Mote-Code V1 1.7](https://huggingface.co/SyruneAi/mote-code-1.7b) — about
1 GB at Q4_K_M — through `llama.cpp`. No API key, no network, nothing leaving
the machine.

You will need `llama-server` on your `PATH`:

```bash
brew install llama.cpp                                    # macOS
winget install llama.cpp                                  # Windows
# Linux: your distro's package, or a release binary
```

The app looks in the usual places (`/opt/homebrew/bin`, `/usr/local/bin`,
`~/.local/bin`, and `PATH`) because a GUI app launched from Finder does not
inherit your shell's `PATH`.

## Build from source

```bash
git clone https://github.com/SyruneAI/syrune.git
cd syrune
npm install
npm run tauri dev        # development, with hot reload
npm run tauri build      # installers for the current platform
```

Requirements: Node 20+, Rust 1.77+, and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your platform.

Tauri cannot cross-compile — a `.dmg` cannot be produced on Linux, or the
reverse. Installers for all three platforms are built by
[`.github/workflows/release.yml`](.github/workflows/release.yml) on a tag.

## How it works

```
src/                     frontend — renders; holds no keys, touches no files
  api.ts                 the entire IPC surface
  main.ts                app shell and the agent loop
  prompts.ts             built-in system prompts

src-tauri/src/
  lib.rs                 Tauri commands — the trust boundary
  providers/             one module per API shape
    openai.rs            OpenAI, OpenRouter, and llama.cpp (same shape)
    anthropic.rs         Messages API, incl. extended thinking
    gemini.rs            streamGenerateContent
    local_tools.rs       GBNF grammar + streamed protocol parser
  tools/                 filesystem, shell, web
  store.rs               conversations and settings on disk
  secrets.rs             OS keychain
  local.rs               llama.cpp runner management
```

### Tool calling on a model that was never trained for it

Mote-Code has no tool-call training, so asking it nicely produces a *sentence
describing* a call rather than a call. Instead, the decoder is constrained with
a [GBNF grammar](https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md)
built from the enabled tool list, so the output is structurally one of:

```
<tool_call>{"name":"read_file","arguments":{"path":"main.py"}}</tool_call>
<answer>free prose, code fences, braces, HTML — anything</answer>
```

The wrapper exists because GBNF can only constrain a branch it can distinguish.
A grammar of `tool | anything` is a no-op: if one alternative accepts every
string, every token is always valid and nothing is masked.

Two things were measured rather than assumed, and both are in the grammar's
comments:

- **Any optional whitespace is a stall point.** With `ws*` after the open tag,
  or between JSON fields, a low-confidence model emits spaces until it hits the
  token limit. The grammar now contains no `ws` rule at all. Bounding the run
  (`ws{0,2}`) only moved the problem to a different input.
- **`llama.cpp` rejects `grammar` and `tools` in the same request.** The grammar
  already enumerates the tool names, so `tools` is only sent when no grammar is
  in play.

The honest limit: this makes calls **well-formed**, not **well-chosen**. Asked
"Hello", the model searches the project. Four prompt variants were tested;
all four mishandled 5/5 greetings. Fixing that needs training data containing
negative examples, not a prompt. **Tools are therefore off by default.**

### Security

The app can run programs, so it says how it decides what it is allowed to do.
Full detail in [SECURITY.md](SECURITY.md); the short version:

- Paths are canonicalised and must resolve inside the folder you chose. `..`
  and symlinks out are rejected before touching the disk; an absolute path is
  accepted only when it resolves inside the folder, because models routinely
  echo back the full path they were shown.
- Commands run as a program plus argument vector, **never through a shell**, so
  `;` and `&&` have no meaning.
- Keys go in the OS keychain; the frontend never receives one.
- Every tool call is shown and approved unless you have allowed that tool.
  Settings can block a tool entirely; a blocked tool is removed from the
  request and from the local grammar, not just hidden in the UI.
- Web fetch follows redirects one checked hop at a time and refuses loopback,
  private, link-local and cloud-metadata addresses. Search uses Bing's HTML
  results with DuckDuckGo as a fallback. Both are best-effort and say so when
  a page or endpoint cannot be parsed.

These are covered by tests (`cargo test`), and the tests are the specification.

## The models

| | |
|---|---|
| [Mote-Code V1 1.7](https://huggingface.co/SyruneAi/mote-code-1.7b) | 1.7B, code-focused, open weights |
| [Mote-Code GGUF](https://huggingface.co/SyruneAi/mote-code-1.7b-GGUF) | Q4_K_M, for `llama.cpp` |

Published with a reproducible benchmark of 50 tasks, 33 of them executed against
real assertions, and a section on the site listing where it fails. It is a
deliberately narrow model and the numbers say so.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). The most useful thing you can send is a
specific input that produces a specific wrong tool call.

## Licence

Apache-2.0. See [LICENSE](LICENSE).
