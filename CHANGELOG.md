# Changelog

All notable changes to the app. Versions are the app's own; the model it can run
is versioned separately and lives on HuggingFace.

## 0.1.1

### Added
- Web search uses Tavily when a key is stored, with the scraped Bing and
  DuckDuckGo paths as fallback. A missing key, an invalid key or an exhausted
  credit balance moves on to the fallback instead of failing the tool.
- Native tool calling for the local model. The checkpoint's own `<tool_call>`
  format and reasoning parser replace the GBNF grammar, so thinking and tools
  can be used in the same turn. `llama-server` is started with `--jinja`.
- A malformed tool call is no longer printed as if it were prose. The broken
  syntax is stripped and the turn says “Tool Call Incomplete”; the model gets
  one chance to repair the call before the turn ends with an error.
- Conversations can be deleted from the sidebar. The Rust command and the
  TypeScript wrapper had existed since the first build, but nothing in the UI
  called them — the delete path was dead code with no test, which is why it went
  unnoticed. Covered by three tests now.
- A failed tool call now triggers a reasoning pass before the model is allowed
  to try again. Reasoning is forced on for that pass even when the user switched
  it off, and tools are withheld for it: the local model's tool grammar applies
  to every token including reasoning, so the two cannot coexist in one request.
  A normal tool-enabled turn follows the reflection.
- Per-tool permissions in Settings. Each tool can be enabled, asked about, or
  blocked. A blocked tool is removed from the request and from the local
  grammar, not merely hidden in the UI.
- A per-turn tool budget and duplicate-call detection. The same call with the
  same arguments is refused instead of being run again, and a turn stops after
  12 calls with an answer rather than looping until the context is gone.
- Greetings and short acknowledgements are answered with tools off. The local
  model called a tool for five of five greetings in testing; not offering a
  tool is the only reliable fix, and the pattern is narrow enough that
  "hi, fix the parser" still gets tools.
- Web search now uses Bing's HTML results as its primary source, with
  DuckDuckGo as a fallback. DuckDuckGo answers automated HTML requests with a
  202 challenge page, so the previous implementation reported "no results" for
  almost every query.
- Web fetch follows redirects one checked hop at a time, refuses loopback,
  private, link-local and cloud-metadata addresses, pins the DNS answer it
  checked, streams the body against a size cap, and rejects non-text content.
  Page titles are included and HTML entities are decoded.

### Fixed
- Tool results were stored with `role: "user"`, so the UI rendered internal
  scaffolding as though the person had typed it. A reply to "Hello" appeared as
  a `YOU` message containing "Tool results: … Continue from this."
- An assistant turn that only made a tool call no longer renders an empty
  message bubble.

### Security
- `dialog:allow-ask` added to the Tauri capability set. Deleting a conversation
  asks for confirmation through the native dialog, falling back to the platform
  `confirm` rather than deleting without asking.

## 0.1.0

First public build.

### Added
- Four cloud providers — OpenAI, Claude, Gemini, OpenRouter — with streaming
  replies and conversation history.
- Reasoning shown in its own collapsible channel rather than mixed into the
  answer, where the provider exposes it.
- Local model support: downloads Mote-Code V1 1.7 as GGUF and runs it through
  `llama.cpp`. No key, no network.
- **Grammar-constrained tool calling.** The local model was never trained on
  tool calls, so a GBNF grammar built from the enabled tool list makes the
  output structurally a call rather than a sentence describing one.
- Tools confined to a user-chosen folder: read, write, list, regex search, run a
  program, fetch a page. Every call is shown before it runs.
- Keys stored in the OS keychain.
- Cross-platform builds via GitHub Actions.

### Known limitations
- Builds are **unsigned**. macOS refuses to open the app on first launch; Windows
  SmartScreen warns. See [docs/UNSIGNED.md](docs/UNSIGNED.md).
- **Tool selection is unreliable on the local model.** Calls are always
  well-formed, but the model reaches for a tool for essentially every message,
  including "Hello". Measured at 5/5 greetings mishandled across four prompt
  variants. Tools default to off because of this.
- Terminal-style coding tasks did not improve over the base model (3/8 on both).
  Published on the model card.
- Code answers get a `Trade-off:` sentence appended even when only code was
  asked for.
