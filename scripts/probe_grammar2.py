#!/usr/bin/env python3
"""Second grammar probe: did the grammar actually constrain anything, or did the
model just emit EOS immediately?

The first probe reported OK for every construct while returning an empty string,
which is exactly what a silently-broken setup looks like. This one prints
finish_reason, token usage and the raw choice so the difference between
"grammar works" and "model said nothing" is visible.
"""
import json, urllib.request, urllib.error

SERVER = "http://127.0.0.1:8973/v1/chat/completions"


def call(grammar=None, prompt="Say the word hello.", max_tokens=32, template_kwargs=None):
    body = {
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens,
        "temperature": 0,
    }
    if grammar:
        body["grammar"] = grammar
    if template_kwargs is not None:
        body["chat_template_kwargs"] = template_kwargs
    request = urllib.request.Request(
        SERVER, data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            payload = json.load(response)
        choice = payload["choices"][0]
        return {
            "content": choice["message"]["content"],
            "finish_reason": choice.get("finish_reason"),
            "usage": payload.get("usage"),
        }
    except urllib.error.HTTPError as error:
        return {"http_error": f"{error.code} {error.read().decode()[:160]}"}


print("--- baseline, no grammar, no template kwargs ---")
print(json.dumps(call(), ensure_ascii=False))

print("\n--- no grammar, thinking explicitly off ---")
print(json.dumps(call(template_kwargs={"enable_thinking": False}), ensure_ascii=False))

print("\n--- grammar forcing the literal hello ---")
print(json.dumps(call(grammar='root ::= "hello"'), ensure_ascii=False))

print("\n--- grammar forcing hello, thinking off ---")
print(json.dumps(call(grammar='root ::= "hello"',
                      template_kwargs={"enable_thinking": False}), ensure_ascii=False))

print("\n--- grammar forcing a JSON object ---")
grammar = 'root ::= "{" ws "\\"tool\\"" ws ":" ws "\\"read_file\\"" ws "}"\nws ::= [ \\t\\n]*'
print(json.dumps(call(grammar=grammar,
                      template_kwargs={"enable_thinking": False}), ensure_ascii=False))
