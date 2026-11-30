#!/usr/bin/env python3
"""Probe which GBNF constructs the running llama-server accepts.

Grammar support varies by build and version, and a rejected grammar shows up as
a 400 with a parse error rather than anything useful. Checking the building
blocks here is faster than debugging a large generated grammar later.
"""
import json, urllib.request, urllib.error

SERVER = "http://127.0.0.1:8973/v1/chat/completions"

CANDIDATES = {
    "plain literal":      'root ::= "hello"',
    "json object":        'root ::= "{" ws "\\"a\\"" ws ":" ws number ws "}"\nws ::= [ \\t\\n]*\nnumber ::= [0-9]+',
    "alternation":        'root ::= "yes" | "no"',
    "any-char class":     'root ::= ">" anychar*\nanychar ::= [^\\x00]',
    "negated brace":      'root ::= ">" [^{}]* ',
    "unicode escape":     'root ::= ">" [^\\x{0}]*',
    "dot":                'root ::= ">" .* ',
    "star on group":      'root ::= ("a" | "b")*',
    "json schema style":  'root ::= object\nobject ::= "{" ws "}"\nws ::= [ \\t\\n\\r]*',
}


def probe(name: str, grammar: str):
    body = json.dumps({
        "messages": [{"role": "user", "content": "Say something."}],
        "max_tokens": 24,
        "temperature": 0,
        "grammar": grammar,
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            payload = json.load(response)
        content = payload["choices"][0]["message"]["content"]
        return "OK  ", repr(content[:60])
    except urllib.error.HTTPError as error:
        detail = error.read().decode()[:160].replace("\n", " ")
        return "HTTP", f"{error.code} {detail}"
    except Exception as error:
        return "ERR ", str(error)[:120]


for name, grammar in CANDIDATES.items():
    status, detail = probe(name, grammar)
    print(f"  {status}  {name:18s} {detail}")
