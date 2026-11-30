//! Write the generated GBNF grammar to a file, for feeding to a live
//! `llama-server`.
//!
//!   cargo run --example dump_grammar -- /tmp/syrune_tools.gbnf
//!
//! This started life as a `#[test]` that wrote to a hardcoded `/tmp/...` path.
//! That was wrong twice over: the path does not exist on Windows, so the test
//! failed there, and a test that writes a file is not a test — it has a side
//! effect and depends on the filesystem, which is how it passed on macOS and
//! broke on Windows for a reason that had nothing to do with the grammar.
//!
//! Producing an artifact by hand is what examples are for. The test suite is
//! now pure.

use syrune_lib::providers::local_tools;
use syrune_lib::tools;

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        // Default into the OS temp directory rather than /tmp, so the example
        // works on Windows too.
        std::env::temp_dir()
            .join("syrune_tools.gbnf")
            .display()
            .to_string()
    });

    let grammar = local_tools::build(&tools::specs())
        .expect("the tool list is non-empty, so a grammar is always produced");

    std::fs::write(&path, &grammar).expect("could not write the grammar");
    eprintln!(
        "wrote {path}  ({} bytes, {} rules)",
        grammar.len(),
        grammar.lines().count()
    );
    eprintln!();
    eprintln!("Feed it to llama-server with:");
    eprintln!(
        "  curl -s localhost:8973/v1/chat/completions -H 'Content-Type: application/json' \\\n    \
         -d \"$(python3 -c 'import json,sys; print(json.dumps({{\\\"messages\\\":[{{\\\"role\\\":\\\"user\\\",\\\"content\\\":\\\"read main.py\\\"}}], \\\"grammar\\\": open(sys.argv[1]).read()}}))' {path})\""
    );
}
