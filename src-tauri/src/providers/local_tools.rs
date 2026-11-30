//! Grammar-constrained tool calling for the local model.
//!
//! Mote-Code V1 1.7 was never trained on tool calls, so it narrates them
//! ("I would call read_file") instead of emitting anything a runtime can
//! execute. Rather than retrain, this module constrains the decoder with a GBNF
//! grammar so the output is *structurally* a tool call or an answer, never a
//! sentence describing one.
//!
//! # The protocol
//!
//! Every reply is wrapped in one of two tags:
//!
//! ```text
//! <tool_call>{"name": "read_file", "arguments": {"path": "main.py"}}</tool_call>
//! <answer>...free prose, code fences, braces, HTML — anything...</answer>
//! ```
//!
//! The wrapper exists because GBNF masking can only constrain a branch it can
//! distinguish. A grammar of `tool | anything` is a no-op: if one alternative
//! accepts every string, every token is always valid and nothing is masked. The
//! leading tag is what makes the two branches separable at the first token.
//!
//! The prose branch is `.` — any character — so markdown, code fences and HTML
//! are unaffected. That matters: this is a coding model, and a prose rule that
//! excluded `<` or `{` would break exactly the output it exists to produce.
//!
//! # Why the arguments are only "some JSON"
//!
//! `arguments` is validated as well-formed JSON but not against each tool's
//! schema. Turning JSON Schema into GBNF is a project of its own, and the
//! runtime already rejects bad arguments with a sentence the model can act on
//! (see `tools::invoke`). The high-value constraint here is the tool *name*:
//! that is what stops the model inventing `read_files` or `open_file`.

use crate::providers::{StreamEvent, ToolSpec};

/// The tags the grammar forces. Kept as constants so the parser and the grammar
/// cannot drift apart.
pub const OPEN_TOOL: &str = "<tool_call>";
pub const CLOSE_TOOL: &str = "</tool_call>";
pub const OPEN_ANSWER: &str = "<answer>";
pub const CLOSE_ANSWER: &str = "</answer>";

/// Build the GBNF string for a set of tools.
///
/// Only these tool names can be produced. With no tools the grammar is not
/// applied at all — a wrapper around a plain answer is pure overhead.
pub fn build(tools: &[ToolSpec]) -> Option<String> {
    if tools.is_empty() {
        return None;
    }

    let names = tools
        .iter()
        .map(|t| format!("\"\\\"{}\\\"\"", escape(&t.name)))
        .collect::<Vec<_>>()
        .join(" | ");

    Some(format!(
        // There is no `ws` rule in this grammar, and that is the whole point.
        //
        // Two stalls were measured before reaching this shape. With `ws*`
        // between the tag and the object, the model emitted spaces until it hit
        // the token limit; with `ws*` between JSON fields it did the same thing
        // inside the object. The cause is the same both times: optional
        // whitespace is always a valid continuation, so a model that is unsure
        // what to write next can keep writing nothing forever. Bounding the run
        // (`ws{0,2}`) only moved the problem to a different input.
        //
        // JSON does not need the whitespace. Removing it means every position has
        // exactly one kind of thing that can come next, and the model is forced
        // to commit. The output is denser to read and completely reliable.
        //
        // `answer` uses `.+` rather than `.*` so an empty answer is not a valid
        // parse — otherwise the model can emit the tag and stop.
        r#"root        ::= tool | answer

tool        ::= "{open_tool}" tool-object "{close_tool}"
answer      ::= "{open_answer}" .+

tool-object ::= "{{" "\"name\"" ":" tool-name "," "\"arguments\"" ":" object "}}"
tool-name   ::= {names}

object      ::= "{{" ( pair ( "," pair )* )? "}}"
pair        ::= string ":" value
value       ::= object | array | string | number | boolean | null
array       ::= "[" ( value ( "," value )* )? "]"
string      ::= "\"" chars "\""
chars       ::= ( [^"\\] | "\\" ( ["\\/bfnrt] | "u" [0-9a-fA-F]{{4}} ) )*
number      ::= "-"? ( "0" | [1-9] [0-9]* ) ( "." [0-9]+ )? ( [eE] [-+]? [0-9]+ )?
boolean     ::= "true" | "false"
null        ::= "null"
"#,
        open_tool = OPEN_TOOL,
        close_tool = CLOSE_TOOL,
        open_answer = OPEN_ANSWER,
        names = names,
    ))
}

/// GBNF literals are double-quoted, so only `"` and `\` need escaping — and a
/// tool name containing either would not survive being sent as JSON anyway.
fn escape(name: &str) -> String {
    name.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A parsed tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub arguments: String,
}

/// Incremental parser for the tagged protocol.
///
/// Streaming means the tags arrive split across chunks — `<too` then `l_call>` —
/// so nothing can be decided until enough characters are in hand. The parser
/// holds a small buffer, decides once, and then either streams prose straight
/// through or accumulates a call until its closing tag.
#[derive(Debug, Default)]
pub struct Protocol {
    mode: Mode,
    /// Characters read so far, before the mode is decided.
    pending: String,
    /// Accumulated body of a tool call.
    body: String,
}

#[derive(Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Undecided,
    Answer,
    Tool,
    /// A tool call has already been emitted. Anything after it is discarded —
    /// without this state the accumulated body was re-parsed on the next chunk
    /// and the same call was reported twice.
    Done,
    /// Output did not start with either tag. Treated as plain prose so a model
    /// that ignores the protocol still produces something readable.
    Raw,
}

/// What the parser produced for one chunk.
#[derive(Debug, Default)]
pub struct Parsed {
    /// Prose to append to the visible answer.
    pub text: String,
    /// A completed tool call, if the closing tag arrived.
    pub call: Option<ToolCall>,
    /// The reply ended mid-tag or mid-call.
    pub malformed: bool,
}

impl Protocol {
    /// Feed a streamed chunk and get back whatever is now decidable.
    pub fn push(&mut self, chunk: &str) -> Parsed {
        let mut out = Parsed::default();
        self.pending.push_str(chunk);

        if self.mode == Mode::Undecided {
            // Decide only once the buffer can distinguish the branches, or once
            // it is clear it never will.
            let looks_like_tag = OPEN_TOOL.starts_with(&self.pending)
                || OPEN_ANSWER.starts_with(&self.pending)
                || self.pending.starts_with(OPEN_TOOL)
                || self.pending.starts_with(OPEN_ANSWER);

            if self.pending.starts_with(OPEN_TOOL) {
                self.mode = Mode::Tool;
                self.pending.drain(..OPEN_TOOL.len());
            } else if self.pending.starts_with(OPEN_ANSWER) {
                self.mode = Mode::Answer;
                self.pending.drain(..OPEN_ANSWER.len());
            } else if !looks_like_tag {
                // Cannot become a tag any more: the model went off-protocol.
                self.mode = Mode::Raw;
            } else {
                return out; // still ambiguous, wait for more
            }
        }

        match self.mode {
            Mode::Answer | Mode::Raw => {
                // Strip the closing tag if the model emits it; the grammar does
                // not require one, but a model may volunteer it.
                let mut text = std::mem::take(&mut self.pending);
                if let Some(idx) = text.find(CLOSE_ANSWER) {
                    text.truncate(idx);
                }
                out.text = text;
            }
            Mode::Tool => {
                if let Some(idx) = self.pending.find(CLOSE_TOOL) {
                    self.body.push_str(&self.pending[..idx]);
                    self.pending.clear();
                    match parse_call(&self.body) {
                        Some(call) => out.call = Some(call),
                        None => out.malformed = true,
                    }
                    // Terminal: the turn produced its call, nothing further
                    // belongs to this reply.
                    self.mode = Mode::Done;
                } else {
                    // Hold back a possible partial closing tag at the tail.
                    let keep = partial_suffix_len(&self.pending, CLOSE_TOOL);
                    let take = self.pending.len() - keep;
                    self.body.push_str(&self.pending[..take]);
                    self.pending = self.pending[take..].to_string();
                }
            }
            Mode::Done => {
                self.pending.clear();
            }
            Mode::Undecided => {}
        }
        out
    }

    /// Called once the stream ends. Surfaces a tool call whose closing tag never
    /// arrived, and any undecided text as prose.
    pub fn finish(&mut self) -> Parsed {
        let mut out = Parsed::default();
        if !self.pending.is_empty() {
            match self.mode {
                Mode::Tool => {
                    self.body.push_str(&std::mem::take(&mut self.pending));
                }
                Mode::Done => self.pending.clear(),
                _ => out.text = std::mem::take(&mut self.pending),
            }
        }
        if self.mode == Mode::Tool && out.call.is_none() && !self.body.trim().is_empty() {
            match parse_call(&self.body) {
                Some(call) => out.call = Some(call),
                None => out.malformed = true,
            }
        }
        out
    }
}

/// How many trailing bytes of `text` could be the start of `tag`.
fn partial_suffix_len(text: &str, tag: &str) -> usize {
    let max = tag.len().min(text.len());
    for len in (1..=max).rev() {
        if text.is_char_boundary(text.len() - len) && text.ends_with(&tag[..len]) {
            return len;
        }
    }
    0
}

/// Parse the body of a tool call.
///
/// Tolerant on purpose: the grammar guarantees well-formed JSON, but a model
/// that ignores the grammar should still be understood when it produces
/// something close. Failing here costs a tool call, not correctness.
fn parse_call(body: &str) -> Option<ToolCall> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let name = value.get("name")?.as_str()?.to_string();
    let arguments = value
        .get("arguments")
        .map(|a| {
            // Some models put the arguments in as an already-encoded string.
            match a {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            }
        })
        .unwrap_or_else(|| "{}".to_string());
    if name.is_empty() {
        return None;
    }
    Some(ToolCall { name, arguments })
}

/// Turn a parsed call into the stream event the frontend already understands.
pub fn into_event(call: ToolCall) -> StreamEvent {
    StreamEvent::ToolCall {
        id: format!("call_{}", uuid::Uuid::new_v4()),
        name: call.name,
        arguments: call.arguments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.to_string(),
            description: String::new(),
            parameters: serde_json::json!({"type": "object"}),
        }
    }

    #[test]
    fn grammar_only_lists_the_given_tools() {
        let grammar = build(&[spec("read_file"), spec("run_command")]).unwrap();
        // Tool names appear as GBNF string literals holding an escaped JSON
        // token: \"read_file\" — that is, the JSON characters "read_file".
        assert!(grammar.contains("\\\"read_file\\\""), "{grammar}");
        assert!(grammar.contains("\\\"run_command\\\""));
        assert!(!grammar.contains("write_file"));
        // The tool branch must be separable from the prose branch.
        assert!(grammar.contains(OPEN_TOOL));
        assert!(grammar.contains(OPEN_ANSWER));
    }

    #[test]
    fn a_completed_call_is_emitted_exactly_once() {
        // The body used to be re-parsed when the next chunk arrived, reporting
        // the same call twice and running the tool twice.
        let mut p = Protocol::default();
        let mut calls = 0;
        for chunk in [
            "<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"a\"}}</tool_call>",
            "trailing text that should be ignored",
        ] {
            if p.push(chunk).call.is_some() {
                calls += 1;
            }
        }
        if p.finish().call.is_some() {
            calls += 1;
        }
        assert_eq!(calls, 1, "call reported {calls} times");
    }

    #[test]
    fn grammar_allows_no_optional_whitespace() {
        // Any unbounded run of spaces is somewhere the model can stall.
        let grammar = build(&[spec("read_file")]).unwrap();
        assert!(
            !grammar.contains("ws"),
            "grammar still has a ws rule: {grammar}"
        );
    }

    #[test]
    fn no_optional_whitespace_after_the_open_tag() {
        // Regression guard for the stall: `ws*` here lets the model emit spaces
        // until it runs out of tokens. Nothing may sit between the tag and `{`.
        // Compared with whitespace collapsed, so reformatting the grammar
        // layout cannot make this pass or fail for the wrong reason.
        let grammar = build(&[spec("read_file")]).unwrap();
        let flat = grammar.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(&format!("tool ::= \"{}\" tool-object", OPEN_TOOL)),
            "{grammar}"
        );
    }

    #[test]
    fn dump_grammar_for_manual_testing() {
        // Writes the real generated grammar so it can be fed to a live
        // llama-server with curl. Guessing at the string in a scratch script is
        // how a grammar passes tests and fails in production.
        let tools = [
            "read_file",
            "write_file",
            "list_dir",
            "search_project",
            "run_command",
            "web_fetch",
            "web_search",
        ]
        .iter()
        .map(|n| spec(n))
        .collect::<Vec<_>>();
        std::fs::write("/tmp/syrune_tools.gbnf", build(&tools).unwrap()).unwrap();
    }

    #[test]
    fn no_tools_means_no_grammar() {
        assert!(build(&[]).is_none());
    }

    #[test]
    fn answer_streams_through_including_markup() {
        let mut p = Protocol::default();
        let first = p.push("<answer>Here is a div: ");
        assert_eq!(first.text, "Here is a div: ");
        let second = p.push("<div class=\"x\">{}</div>");
        assert_eq!(second.text, "<div class=\"x\">{}</div>");
        assert!(p.finish().call.is_none());
    }

    #[test]
    fn tags_split_across_chunks_still_parse() {
        let mut p = Protocol::default();
        let mut text = String::new();
        let mut found = None;
        // One character per chunk: the worst case for a parser that decides too
        // early. The tags and the JSON are both split this way.
        for ch in
            "<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"a\"}}</tool_call>".chars()
        {
            let parsed = p.push(&ch.to_string());
            text.push_str(&parsed.text);
            if let Some(call) = parsed.call {
                found = Some(call);
            }
        }
        assert_eq!(text, "", "a tool reply must not also render as prose");
        let call = found.or_else(|| p.finish().call).expect("no call parsed");
        assert_eq!(call.name, "read_file");
        assert!(call.arguments.contains("\"path\""));
    }

    #[test]
    fn tool_call_parses_when_delivered_whole() {
        let mut p = Protocol::default();
        let parsed = p.push(
            "<tool_call>{\"name\": \"write_file\", \"arguments\": {\"path\": \"x\", \"content\": \"{ }\"}}</tool_call>",
        );
        let call = parsed.call.expect("call");
        assert_eq!(call.name, "write_file");
        let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap();
        assert_eq!(args["content"], "{ }");
    }

    #[test]
    fn off_protocol_output_is_still_readable() {
        let mut p = Protocol::default();
        let parsed = p.push("Sure, here is the code:");
        assert_eq!(parsed.text, "Sure, here is the code:");
    }

    #[test]
    fn braces_inside_a_call_do_not_confuse_the_split() {
        let mut p = Protocol::default();
        let parsed = p.push(
            "<tool_call>{\"name\":\"run_command\",\"arguments\":{\"args\":[\"a\",\"b\"]}}</tool_call>",
        );
        assert_eq!(parsed.call.unwrap().name, "run_command");
    }
}
