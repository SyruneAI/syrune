//! Shell tool.
//!
//! A program plus an argument vector, executed directly — never through `sh -c`
//! or `cmd /c`. That single decision removes the entire class of injection bugs
//! where a model writes `foo; rm -rf ~` and the interpreter obliges.
//!
//! The cost is that pipes, globs and redirection do not work. That is a real
//! loss, and it is the right trade: a model that needs to chain commands can
//! call this tool twice.

use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Output beyond this is truncated. A build log can be tens of megabytes and
/// none of it belongs in a context window.
const MAX_OUTPUT_BYTES: usize = 32 * 1024;

/// Programs the model may not run, whatever the user approves.
///
/// This is not a security boundary — the OS permissions of the app are — but it
/// stops the most common way a model destroys a working directory by accident.
const BLOCKED: &[&str] = &[
    "rm",
    "rmdir",
    "shutdown",
    "reboot",
    "halt",
    "mkfs",
    "diskutil",
    "fdisk",
    "format",
    "dd",
    "killall",
    "chown",
    "chmod",
    // Shells are blocked too. `run_command` passes a program and an argument
    // vector with no shell, so `rm` cannot be reached directly — but
    // `bash -c "rm -rf ..."` is a trivial way around that rule. A model that
    // wants to delete something can say so; it does not get a shell.
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "cmd",
    "powershell",
    "pwsh",
];

pub async fn run(
    root: &Path,
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> Result<String, String> {
    if program.trim().is_empty() {
        return Err("program is empty".into());
    }

    // Compare on the file stem so "./rm", "/bin/rm" and "rm" are all caught.
    let stem = Path::new(program)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if BLOCKED.contains(&stem.as_str()) {
        return Err(format!(
            "`{program}` is on the blocked list and will not be run from here. \
             If you need to remove a file, tell the user which one and why."
        ));
    }

    // Resolve the program before spawning so the error names the missing tool
    // rather than reporting a generic spawn failure.
    let resolved = which::which(program)
        .map_err(|_| format!("`{program}` is not installed or not on PATH"))?;

    let mut command = Command::new(resolved);
    command
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Without this a runaway child outlives the app on macOS and Linux.
        .kill_on_drop(true);

    let child = command
        .spawn()
        .map_err(|e| format!("could not start `{program}`: {e}"))?;

    let output = tokio::time::timeout(
        std::time::Duration::from_millis(timeout_ms),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| {
        format!(
            "`{program}` did not finish within {}s and was stopped",
            timeout_ms / 1000
        )
    })?
    .map_err(|e| format!("`{program}` failed: {e}"))?;

    let mut stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let mut stderr = String::from_utf8_lossy(&output.stderr).to_string();
    truncate(&mut stdout);
    truncate(&mut stderr);

    let code = output
        .status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "killed by signal".to_string());

    let mut report = format!("$ {program} {}\n[exit {code}]\n", args.join(" "));
    if !stdout.trim().is_empty() {
        report.push_str("\n--- stdout ---\n");
        report.push_str(&stdout);
    }
    if !stderr.trim().is_empty() {
        report.push_str("\n--- stderr ---\n");
        report.push_str(&stderr);
    }
    if stdout.trim().is_empty() && stderr.trim().is_empty() {
        report.push_str("\n(no output)");
    }
    Ok(report)
}

fn truncate(text: &mut String) {
    if text.len() > MAX_OUTPUT_BYTES {
        // Truncate on a char boundary; slicing bytes mid-character panics.
        let mut cut = MAX_OUTPUT_BYTES;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[output truncated]");
    }
}

/// Kept so the module has one place that mentions reading a stream, which is
/// where a future progress-reporting version would hook in.
#[allow(dead_code)]
async fn drain<R: tokio::io::AsyncRead + Unpin>(mut reader: R) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[tokio::test]
    async fn shells_are_blocked_so_rm_cannot_be_reached_through_one() {
        let error = run(
            Path::new("."),
            "bash",
            &["-c".into(), "rm -rf /".into()],
            1000,
        )
        .await
        .unwrap_err();
        assert!(error.contains("blocked"), "{error}");
    }

    #[tokio::test]
    async fn blocks_destructive_programs() {
        let root = std::env::temp_dir();
        assert!(run(&root, "rm", &["-rf".into(), "/".into()], 1000)
            .await
            .is_err());
        assert!(run(&root, "/bin/rm", &[], 1000).await.is_err());
    }

    #[tokio::test]
    async fn runs_without_a_shell() {
        let root = std::env::temp_dir();
        // If this went through a shell, `;` would run a second command. It must
        // arrive as a literal argument instead.
        let out = run(&root, "echo", &["hello; whoami".into()], 5000)
            .await
            .unwrap();
        assert!(out.contains("hello; whoami"), "{out}");
    }
}
