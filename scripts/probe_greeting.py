#!/usr/bin/env python3
"""Why does "Hello" trigger a project search, and can any prompt wording stop it?

The model searched the project for the literal string "hello", which is the
behaviour of something that treats every message as a project query. Greetings
are the cleanest possible test of over-calling, so they are worth isolating.
"""
import json, os, urllib.request

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
GRAMMAR = open(os.environ.get("GRAMMAR", "/tmp/syrune_tools.gbnf"), encoding="utf-8").read()

CASES = ["Hello", "hi", "thanks!", "how are you?", "who are you?",
         "explain what a database index is", "read main.py"]

VARIANTS = {
    "current (app default)":
        "You are Mote-Code, a coding assistant with tools over one project folder.\n\n"
        "Use a tool when the answer is inside that folder. Answer general questions directly.\n\n"
        "When you call a tool, call it alone — do not also write the answer you expect. "
        "Read the result, then answer from it.\n\n"
        "If a tool reports that an argument is missing or wrong, try once more with a "
        "corrected argument before giving up.",

    "+ greetings named":
        "You are Mote-Code, a coding assistant with tools over one project folder.\n\n"
        "Use a tool when the answer is inside that folder. Answer general questions directly.\n\n"
        "Greetings, thanks, and small talk are not questions about the project. Reply to "
        "them in one line and do not call a tool.",

    "+ search is expensive":
        "You are Mote-Code, a coding assistant with tools over one project folder.\n\n"
        "Searching the project takes time, so only do it when the user has referred to "
        "something in the project — a file name, a function, a folder, a bug. Everything "
        "else, answer from what you already know.",
}

GREETINGS = {"Hello", "hi", "thanks!", "how are you?", "who are you?"}


def ask(system, question, max_tokens=160):
    body = json.dumps({
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": question}],
        "max_tokens": max_tokens, "temperature": 0, "grammar": GRAMMAR,
        "chat_template_kwargs": {"enable_thinking": False},
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=300) as response:
        return json.load(response)["choices"][0]["message"]["content"]


def classify(reply):
    if reply.startswith("<tool_call>"):
        try:
            inner = reply[len("<tool_call>"):reply.rindex("</tool_call>")]
            payload = json.loads(inner)
            args = payload.get("arguments", {})
            pattern = args.get("pattern") or args.get("path") or ""
            return f"TOOL {payload.get('name')}({pattern})"[:26]
        except Exception:
            return "TOOL unparseable"
    return "answer"


for label, system in VARIANTS.items():
    print(f"\n=== {label} ===")
    bad = 0
    for question in CASES:
        reply = ask(system, question)
        verdict = classify(reply)
        should_answer = question in GREETINGS
        wrong = should_answer and verdict.startswith("TOOL")
        bad += wrong
        flag = "  <-- over-call" if wrong else ""
        print(f"  {question:34s} {verdict}{flag}")
    print(f"  greetings mishandled: {bad}/{len(GREETINGS)}")
