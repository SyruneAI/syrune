#!/usr/bin/env python3
"""Compare tool-branch grammars on the real model.

Two things are being decided here, and both should be settled by measurement
rather than taste:

  1. Whether optional whitespace directly after `<tool_call>` should be allowed.
     With `ws*` a low-confidence model emits spaces until it runs out of tokens.
  2. Whether `arguments` should be any JSON value or forced to an object. Most
     tools take named arguments, and an array is valid JSON but always wrong.
"""
import json, urllib.request, urllib.error

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
KW = {"enable_thinking": False}

TOOL_NAMES = '"\\"read_file\\"" | "\\"write_file\\"" | "\\"list_dir\\"" | "\\"search_project\\""'

JSON_RULES = (
    'tool-name  ::= ' + TOOL_NAMES + '\n'
    'value      ::= object | array | string | number | boolean | null\n'
    'object     ::= "{" ( pair ( ws "," ws pair )* )? "}"\n'
    'pair       ::= string ws ":" ws value\n'
    'array      ::= "[" ( value ( ws "," ws value )* )? "]"\n'
    'string     ::= "\\"" chars "\\""\n'
    'chars      ::= ( [^"\\\\] | "\\\\" ["\\\\/bfnrt] )*\n'
    'number     ::= "-"? [0-9]+ ("." [0-9]+)?\n'
    'boolean    ::= "true" | "false"\n'
    'null       ::= "null"\n'
)

ARGS_ANY = ('tool-object ::= "{" ws "\\"name\\"" ws ":" ws tool-name ws "," ws '
            '"\\"arguments\\"" ws ":" ws value ws "}"\n')
ARGS_OBJECT = ('tool-object ::= "{" ws "\\"name\\"" ws ":" ws tool-name ws "," ws '
               '"\\"arguments\\"" ws ":" ws object ws "}"\n')

VARIANTS = {
    "ws* after tag, args=any":
        'root ::= "<tool_call>" ws tool-object ws "</tool_call>" | "<answer>" .*\n'
        'ws ::= [ \\t\\n]*\n' + ARGS_ANY + JSON_RULES,
    "no ws after tag, args=any":
        'root ::= "<tool_call>" tool-object "</tool_call>" | "<answer>" .*\n'
        'ws ::= [ \\t\\n]*\n' + ARGS_ANY + JSON_RULES,
    "no ws after tag, args=object":
        'root ::= "<tool_call>" tool-object "</tool_call>" | "<answer>" .*\n'
        'ws ::= [ \\t\\n]*\n' + ARGS_OBJECT + JSON_RULES,
    "ws{0,2} after tag, args=object":
        'root ::= "<tool_call>" ws tool-object ws "</tool_call>" | "<answer>" .*\n'
        'ws ::= [ \\t\\n]{0,2}\n' + ARGS_OBJECT + JSON_RULES,
}

CASES = [
    ("read main.py and tell me what it does", "read_file"),
    ("write a python function that reverses a word", "either"),
    ("list the files in this folder", "list_dir"),
    ("explain what a database index is", "answer"),
]


def run(grammar, question, max_tokens=220):
    body = json.dumps({
        "messages": [
            {"role": "system", "content":
                "You are Mote-Code, a coding assistant with tools over one project folder."},
            {"role": "user", "content": question},
        ],
        "max_tokens": max_tokens, "temperature": 0.2, "grammar": grammar,
        "chat_template_kwargs": KW,
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=300) as response:
        payload = json.load(response)
    choice = payload["choices"][0]
    return choice["message"]["content"], choice.get("finish_reason")


def judge(content, reason):
    if content.startswith("<tool_call>"):
        try:
            payload = json.loads(
                content[len("<tool_call>"):content.rindex("</tool_call>")].strip()
            )
            name = payload.get("name", "?")
            args = payload.get("arguments")
            kind = "object-args" if isinstance(args, dict) else f"{type(args).__name__}-args"
            return f"TOOL {name} ({kind})"
        except Exception:
            return "TOOL unparseable"
    if content.startswith("<answer>"):
        if reason == "length" and content.count(" ") > 60:
            return "STALLED (whitespace until token limit)"
        return "ANSWER"
    return "OFF-PROTOCOL"


print(f"{'variant':32s} " + " ".join(f"{q[:16]:>18s}" for q, _ in CASES))
for label, grammar in VARIANTS.items():
    cells = []
    for question, _ in CASES:
        try:
            content, reason = run(grammar, question)
            cells.append(judge(content, reason))
        except urllib.error.HTTPError as error:
            cells.append(f"HTTP{error.code}")
    print(f"{label:32s} " + " ".join(f"{c:>18s}" for c in cells))

print("\n--- raw output of the most promising variant ---")
best = "no ws after tag, args=object"
for question, _ in CASES:
    content, reason = run(VARIANTS[best], question)
    print(f"  Q: {question}")
    print(f"     {content[:150]!r}")
