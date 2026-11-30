/**
 * Minimal markdown renderer.
 *
 * Model output is untrusted text. The rule here is that escaping happens first
 * and structure is added second, so there is no input that can produce a tag the
 * renderer did not intend. String-concatenating HTML with model output inline is
 * how a chat app turns into an XSS vector, and it costs nothing to avoid.
 *
 * Deliberately not a full markdown implementation: code fences, inline code,
 * headings, lists, bold/italic and links. Anything more is a library's job.
 */

function escapeHtml(input: string): string {
  return input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** Inline spans, applied to already-escaped text. */
function inline(text: string): string {
  return text
    .replace(/`([^`]+)`/g, (_m, code: string) => `<code>${code}</code>`)
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|\W)\*([^*\n]+)\*(?=\W|$)/g, "$1<em>$2</em>")
    .replace(
      /\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g,
      (_m, label: string, href: string) =>
        `<a href="${href}" target="_blank" rel="noopener noreferrer">${label}</a>`,
    );
}

export function renderMarkdown(source: string): string {
  const lines = source.split("\n");
  const html: string[] = [];
  let inFence = false;
  let fenceLanguage = "";
  let buffer: string[] = [];
  let listOpen: "ul" | "ol" | null = null;

  const closeList = () => {
    if (listOpen) {
      html.push(`</${listOpen}>`);
      listOpen = null;
    }
  };

  for (const line of lines) {
    const fence = line.match(/^\s*```(\w*)\s*$/);
    if (fence) {
      if (inFence) {
        const code = escapeHtml(buffer.join("\n"));
        html.push(
          `<pre data-lang="${fenceLanguage}"><code>${code}</code></pre>`,
        );
        buffer = [];
        inFence = false;
        fenceLanguage = "";
      } else {
        closeList();
        inFence = true;
        fenceLanguage = fence[1] ?? "";
      }
      continue;
    }

    if (inFence) {
      buffer.push(line);
      continue;
    }

    if (line.trim() === "") {
      closeList();
      continue;
    }

    const heading = line.match(/^(#{1,4})\s+(.*)$/);
    if (heading) {
      closeList();
      const level = heading[1].length;
      html.push(`<h${level}>${inline(escapeHtml(heading[2]))}</h${level}>`);
      continue;
    }

    const ordered = line.match(/^\s*\d+[.)]\s+(.*)$/);
    const bullet = line.match(/^\s*[-*+]\s+(.*)$/);
    if (ordered || bullet) {
      const wanted = ordered ? "ol" : "ul";
      if (listOpen !== wanted) {
        closeList();
        html.push(`<${wanted}>`);
        listOpen = wanted;
      }
      html.push(`<li>${inline(escapeHtml((ordered ?? bullet)![1]))}</li>`);
      continue;
    }

    closeList();
    html.push(`<p>${inline(escapeHtml(line))}</p>`);
  }

  // An unclosed fence is common when a reply is still streaming; render what
  // there is rather than swallowing the code block.
  if (inFence && buffer.length) {
    html.push(`<pre data-lang="${fenceLanguage}"><code>${escapeHtml(buffer.join("\n"))}</code></pre>`);
  }
  closeList();

  return html.join("\n");
}

/** First line of a message, for the sidebar title. */
export function titleFrom(text: string, limit = 48): string {
  const first = text.trim().split("\n").find((l) => l.trim().length > 0) ?? "New conversation";
  return first.length > limit ? `${first.slice(0, limit - 1)}…` : first;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
}
