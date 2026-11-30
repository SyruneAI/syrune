#!/usr/bin/env python3
"""Does branch order in the grammar, or prompt wording, change when the model
reaches for a tool?

The grammar now guarantees a well-formed call. It says nothing about whether a
call was warranted, and a 1.7B model currently calls one for general knowledge
questions. Both knobs below are cheap to try and cheap to measure, so there is no
reason to guess.
"""
import json, os, urllib.request

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
BASE = open(os.environ.get("GRAMMAR", "/tmp/syrune_tools.gbnf"), encoding="utf-8").read()

PROMPTS = {
    "short": "You are Mote-Code, a coding assistant with tools over one project folder.",
    "explicit": (
        "You are Mote-Code, a coding assistant running locally. You have tools over ONE "
        "project folder on this computer: read_file, write_file, list_dir, search_project, "
        "run_command, web_fetch, web_search.\n\n"
        "Use a tool only when the answer is in that folder or on this machine. "
        "A general question — what something is, how something works, how to write a "
        "function — is answered directly from what you already know; do not search for it.\n\n"
        "If you are unsure whether the project is involved, answer directly."
    ),
}

CASES = [
    ("read main.py and tell me what it does", "tool"),
    ("what files are in this folder?", "tool"),
    ("explain what a database index is, in two sentences", "answer"),
    ("write a python function that reverses a word", "answer"),
    ("what does this project do?", "tool"),
    ("why is the sky blue?", "answer"),
]


def run(grammar, system, question, max_tokens=200):
    body = json.dumps({
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": question}],
        "max_tokens": max_tokens, "temperature": 0.2, "grammar": grammar,
        "chat_template_kwargs": {"enable_thinking": False},
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=300) as response:
        payload = json.load(response)
    return payload["choices"][0]["message"]["content"]


def kind(reply):
    if reply.startswith("<tool_call>"):
        try:
            inner = reply[len("<tool_call>"):reply.rindex("</tool_call>")]
            return "tool:" + json.loads(inner).get("name", "?")
        except Exception:
            return "tool:unparseable"
    return "answer"


VARIANTS = {
    "tool|answer + short":    (BASE, PROMPTS["short"]),
    "answer|tool + short":    (BASE.replace("root        ::= tool | answer",
                                            "root        ::= answer | tool"), PROMPTS["short"]),
    "tool|answer + explicit": (BASE, PROMPTS["explicit"]),
    "answer|tool + explicit": (BASE.replace("root        ::= tool | answer",
                                            "root        ::= answer | tool"), PROMPTS["explicit"]),
}

print(f"{'variant':26s}" + "".join(f"{q[:13]:>16s}" for q, _ in CASES))
for label, (grammar, system) in VARIANTS.items():
    cells = []
    for question, _ in CASES:
        try:
            cells.append(kind(run(grammar, system, question)))
        except Exception as error:
            cells.append(f"err:{str(error)[:10]}")
    print(f"{label:26s}" + "".join(f"{c:>16s}" for c in cells))

print("\nexpected:" + "".join(f"{e:>16s}" for _, e in CASES))
