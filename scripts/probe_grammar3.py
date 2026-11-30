#!/usr/bin/env python3
"""Can a GBNF grammar carry a free-text branch next to a structured one?

If yes, a normal prose answer stays unconstrained (markdown, code fences, braces
and all) and only tool calls are forced into JSON. If no, every reply has to be
JSON, which changes how answers look. Worth two minutes to find out.
"""
import json, urllib.request, urllib.error

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
KW = {"enable_thinking": False}


def call(grammar, prompt, max_tokens=90):
    body = {
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens,
        "temperature": 0,
        "chat_template_kwargs": KW,
    }
    if grammar:
        body["grammar"] = grammar
    request = urllib.request.Request(
        SERVER, data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            payload = json.load(response)
        return payload["choices"][0]["message"]["content"]
    except urllib.error.HTTPError as error:
        return f"HTTP {error.code}: {error.read().decode()[:140]}"


PROMPT = ("Write a Python function that builds a dict of word counts, with a "
          "docstring. Use a code fence.")

ASKS = "Explain what a database index is in two sentences."

print("=== no grammar (reference: what a normal answer looks like) ===")
print(call(None, PROMPT)[:400])

print("\n=== does `.` mean 'any character'? root ::= '> ' .* ===")
print(repr(call('root ::= "> " .*', ASKS)[:200]))

print("\n=== two-branch: prose vs tagged tool call ===")
grammar = (
    'root     ::= tool | prose\n'
    'tool     ::= "<tool_call>" ws json ws "</tool_call>"\n'
    'json     ::= "{" ws "\\"name\\"" ws ":" ws "\\"read_file\\"" ws "}"\n'
    'ws       ::= [ \\t\\n]*\n'
    'prose    ::= "<answer>" [^<]* \n'
)
print(repr(call(grammar, ASKS)[:300]))
print(repr(call(grammar, "Read the file main.py for me.")[:300]))
