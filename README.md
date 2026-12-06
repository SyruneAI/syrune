<div align="center">

# Syrune

**Small language models that run on your own machine.**

1.7B parameters · open weights · no account, no API key

</div>

---

## Mote-code V2 1.7B

The current model. A 1.7B code model for the web stack — a Python endpoint, a
page with a form, a bit of SQL, a terminal one-liner — that runs on a laptop and
says where it stops being useful.

| Metric | V1 | **V2** |
|---|---:|---:|
| Code, executed (33 tasks) | 22/33 | **23/33** |
| Tool calls (38 cases) | 37/38 | **38/38** |
| HTML / CSS (8 tasks) | 4/7 | **8/8** |
| Bash (4 tasks) | 1/4 | **3/4** |
| General suite (100 questions) | 95/100 | **96/100** |
| └ identity excluded | 85/90 | **86/90** |

The last row is the point: strip the identity questions and V2 scores 86/90,
the same as the untouched base model. V1 was at 85/90 — V2 adds a persona and
tool calling and pays nothing for them.

What it still gets wrong is in the [model card](https://huggingface.co/SyruneAi/mote-code-2-1.7b):
multi-constraint CSS, facts, and a thinking mode that occasionally misreads
`What is X?` as an identity question.

- Weights — [SyruneAi/mote-code-2-1.7b](https://huggingface.co/SyruneAi/mote-code-2-1.7b) (3.46 GB)
- GGUF Q4_K_M — [SyruneAi/mote-code-2-1.7b-GGUF](https://huggingface.co/SyruneAi/mote-code-2-1.7b-GGUF) (1.10 GB)
- Model page — [syrune.com/mote](https://syrune.com/mote)
- Release notes — [v0.2.0](https://github.com/SyruneAI/syrune/releases/tag/v0.2.0)

```bash
# llama.cpp
llama-server -hf SyruneAi/mote-code-2-1.7b-GGUF:Q4_K_M --jinja --ctx-size 262144

# Ollama (full 262k context, thinking on)
OLLAMA_CONTEXT_LENGTH=262144 ollama serve
ollama run hf.co/SyruneAi/mote-code-2-1.7b-GGUF:Q4_K_M
```

`--jinja` matters: the chat template supplies the identity, so no system prompt
is needed. Pass your own and it is kept.

Thinking stays on, and the full 262,144-token context is available. Ollama
defaults to 4,096 tokens, so the server is launched with the longer limit.

## Models

| Model | Status | Links |
|---|---|---|
| **Mote-code V2 1.7B** | current | [weights](https://huggingface.co/SyruneAi/mote-code-2-1.7b) · [GGUF](https://huggingface.co/SyruneAi/mote-code-2-1.7b-GGUF) · [page](https://syrune.com/mote) |
| Haze | in the works | [page](https://syrune.com/haze) |
| Mote-code V1 1.7B | legacy, kept for reproducibility | [weights](https://huggingface.co/SyruneAi/mote-code-1.7b) · [page](https://syrune.com/legacy) |

## Why local

A model that runs on the machine in front of you costs nothing per query, works
offline, and never sends your text anywhere. That is a different product from a
frontier model, and we treat it as one.

Every number above is a measurement we ran ourselves. Where a fine-tune gives
something up to gain something else, the table says so.

## The desktop app

The previous macOS app has been retired while we rebuild it. This repository
currently ships models and their weights; when the new app exists, it will live
here too.

## Contact

syruneai@outlook.com · [syrune.com](https://syrune.com)
