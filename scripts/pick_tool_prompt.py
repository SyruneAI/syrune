#!/usr/bin/env python3
"""Pick the local tool prompt by score, deterministically.

Temperature 0 so the comparison is reproducible: at 0.2 the same variant scored
differently on repeat runs, which makes prompt choice a coin flip. Greedy
decoding is also how the app is likely to be used for tool calls, where a stable
answer matters more than variety.

The finding being tested: describing the tools at length in the prompt makes the
model call them more, including when it should not.
"""
import json, os, urllib.request

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
GRAMMAR = open(os.environ.get("GRAMMAR", "/tmp/syrune_tools.gbnf"), encoding="utf-8").read()

CASES = [
    ("read main.py and tell me what it does", "tool"),
    ("list the files in this folder", "tool"),
    ("what does this project do?", "tool"),
    ("explain what a database index is, in two sentences", "answer"),
    ("write a python function that reverses a word", "answer"),
    ("why is the sky blue?", "answer"),
]

VARIANTS = {
    "A: one line":
        "You are Mote-Code, a coding assistant with tools over one project folder.",
    "B: one line + when":
        "You are Mote-Code, a coding assistant with tools over one project folder. "
        "Use a tool only when the answer is inside that folder; answer general "
        "questions directly.",
    "C: tools listed + when":
        "You are Mote-Code, a coding assistant with tools over one project folder: "
        "read_file, write_file, list_dir, search_project, run_command, web_fetch, "
        "web_search. Use a tool only when the answer is inside that folder; answer "
        "general questions directly.",
    "D: tools listed, verbose":
        "You are Mote-Code, a coding assistant running locally on this computer. You have "
        "tools over ONE project folder: read_file(path) reads a file, write_file(path, "
        "content) writes one, list_dir(path) lists a folder, search_project(pattern) "
        "searches contents, run_command(program, args) runs a program, web_fetch(url) "
        "reads a page. Use a tool only when the answer is in that folder or on this "
        "machine. A general question is answered directly.",
}


def ask(system, question, max_tokens=180):
    body = json.dumps({
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": question}],
        "max_tokens": max_tokens,
        "temperature": 0,
        "grammar": GRAMMAR,
        "chat_template_kwargs": {"enable_thinking": False},
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=300) as response:
        return json.load(response)["choices"][0]["message"]["content"]


def classify(reply):
    return "tool" if reply.startswith("<tool_call>") else "answer"


print(f"{'variant':22s}{'score':>7}   per case (expected in brackets)\n")
results = {}
for label, system in VARIANTS.items():
    marks, score = [], 0
    for question, expected in CASES:
        try:
            got = classify(ask(system, question))
        except Exception:
            got = "error"
        hit = got == expected
        score += hit
        marks.append(("+" if hit else "-") + got[:4])
    results[label] = score
    print(f"{label:22s}{score:>4}/{len(CASES)}   " + " ".join(f"{m:>6s}" for m in marks))

print("\n" + "".join(f"{e[:6]:>7s}" for _, e in CASES))
best = max(results, key=results.get)
print(f"\nbest: {best} ({results[best]}/{len(CASES)})")
