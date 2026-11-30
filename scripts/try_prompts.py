#!/usr/bin/env python3
"""Run the app's system prompts against a live local Mote and show what happens.

Written because "here is a prompt" is not evidence that the prompt works. This
sends each prompt to the running llama-server and prints the reply, so the
wording can be judged against real output from a 1.7B model.

  python scripts/try_prompts.py                 # all cases
  python scripts/try_prompts.py --only local    # one prompt
"""
import argparse, json, re, sys, urllib.request

SERVER = "http://127.0.0.1:8973/v1/chat/completions"
HERE = __file__.rsplit("/", 1)[0]
PROMPTS = {
    "local": f"{HERE}/../prompts/local-code.md",
    "professional": f"{HERE}/../prompts/professional.md",
}


def load_prompt(path: str) -> str:
    """Pull the fenced block out of a prompt markdown file."""
    text = open(path, encoding="utf-8").read()
    match = re.search(r"```\n(.*?)```", text, re.S)
    if not match:
        sys.exit(f"no fenced prompt block in {path}")
    return match.group(1).strip()


def ask(system: str, user: str, max_tokens: int = 500, temperature: float = 0.3) -> str:
    body = json.dumps({
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_tokens": max_tokens,
        "temperature": temperature,
        # Mote answers directly; the reasoning channel is not what we are judging.
        "chat_template_kwargs": {"enable_thinking": False},
    }).encode()
    request = urllib.request.Request(
        SERVER, data=body, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=300) as response:
        payload = json.load(response)
    return payload["choices"][0]["message"]["content"].strip()


CASES = [
    ("local", "说明你在这个窗口里能做什么，用中文回答，三句话以内。"),
    ("local", "Add a rate limit to the login endpoint. Which file would you look at first, and why?"),
    ("local", "This project has a bug where timestamps are off by an hour. What is your first step?"),
    ("professional", "Design a settings page for a desktop app. A short description, no code."),
    ("professional", "Review this CSS: .card { padding: 8px; border: 3px solid red; box-shadow: 0 8px 30px blue; }"),
    ("professional", "Should I use Redux or local state for a 3-screen app? Pick one."),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", choices=sorted(PROMPTS), help="run one prompt's cases")
    args = ap.parse_args()

    loaded = {name: load_prompt(path) for name, path in PROMPTS.items()}
    for name, prompt in loaded.items():
        print(f"  {name}: {len(prompt.split())} words")

    for name, question in CASES:
        if args.only and name != args.only:
            continue
        print("\n" + "=" * 78)
        print(f"[{name}] {question}")
        print("-" * 78)
        try:
            print(ask(loaded[name], question))
        except Exception as error:
            print(f"  request failed: {error}")


if __name__ == "__main__":
    main()
