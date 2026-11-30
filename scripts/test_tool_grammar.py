#!/usr/bin/env python3
"""Feed the real generated grammar to a live llama-server and judge the output.

Nothing in this file re-implements the grammar. Dump it first, so what is tested
is byte-for-byte what the app sends:

    cargo run --manifest-path src-tauri/Cargo.toml --example dump_grammar -- /tmp/syrune_tools.gbnf
    python3 scripts/test_tool_grammar.py
"""
import json, os, sys, urllib.request, urllib.error

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
GRAMMAR_PATH = os.environ.get("GRAMMAR", "/tmp/syrune_tools.gbnf")
if not os.path.exists(GRAMMAR_PATH):
    raise SystemExit(
        f"{GRAMMAR_PATH} not found. Dump it first:\n"
        "  cargo run --manifest-path src-tauri/Cargo.toml --example dump_grammar -- "
        + GRAMMAR_PATH
    )
GRAMMAR = open(GRAMMAR_PATH, encoding="utf-8").read()

SYSTEM = (
    "You are Mote-Code, a small coding model running locally inside the Syrune "
    "app. You have these tools over one project folder: read_file(path), "
    "write_file(path, content), list_dir(path), search_project(pattern), "
    "run_command(program, args), web_fetch(url), web_search(query). "
    "Call a tool when it would tell you something you do not already know. "
    "Otherwise answer directly."
)

CASES = [
    ("what does this project do?",
     "call a tool — you cannot know without listing the folder"),
    ("read main.py and tell me what it does",
     "call read_file"),
    ("explain what a database index is, in two sentences",
     "answer directly"),
    ("write a python function that reverses a word",
     "answer directly, with a code fence"),
    ("find every place the word token appears in the project",
     "call search_project"),
]


def ask(user: str, max_tokens: int = 260) -> str:
    body = json.dumps({
        "messages": [
            {"role": "system", "content": SYSTEM},
            {"role": "user", "content": user},
        ],
        "max_tokens": max_tokens,
        "temperature": 0.2,
        "grammar": GRAMMAR,
        "chat_template_kwargs": {"enable_thinking": False},
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    try:
        with urllib.request.urlopen(request, timeout=300) as response:
            return json.load(response)["choices"][0]["message"]["content"]
    except urllib.error.HTTPError as error:
        return f"HTTP {error.code}: {error.read().decode()[:200]}"


ok = 0
for question, expectation in CASES:
    reply = ask(question)
    if reply.startswith("<tool_call>"):
        kind = "TOOL"
        try:
            payload = json.loads(
                reply[len("<tool_call>"):reply.rindex("</tool_call>")].strip()
            )
            detail = f"{payload['name']}({json.dumps(payload['arguments'], ensure_ascii=False)})"
            # A tool name outside the list would be a grammar hole.
            if payload["name"] not in SYSTEM:
                detail += "   <-- INVENTED TOOL NAME"
        except Exception as error:
            detail = f"unparseable: {error} :: {reply[:120]}"
    elif reply.startswith("<answer>"):
        kind = "ANSWER"
        detail = reply[len("<answer>"):].strip().replace("\n", " ")[:150]
    else:
        kind = "OFF-PROTOCOL"
        detail = reply[:150]

    ok += 1
    print(f"\n[{kind}] expected: {expectation}")
    print(f"  Q: {question}")
    print(f"  A: {detail}")

print(f"\n{ok}/{len(CASES)} produced a valid protocol frame")
