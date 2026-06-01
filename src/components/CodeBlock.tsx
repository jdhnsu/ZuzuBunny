import { useMemo, useState, type ReactNode } from "react";
import { Icon } from "./Icon";

type CodeBlockProps = {
  language: string;
  code: string;
  /** 是否显示执行按钮。 */
  runnable?: boolean;
  /** 执行中（外部状态）。 */
  running?: boolean;
  /** 已经执行过且成功，按钮变为「重跑」语义。 */
  done?: boolean;
  onRun?: () => void;
};

export function CodeBlock({
  language,
  code,
  runnable = false,
  running = false,
  done = false,
  onRun,
}: CodeBlockProps) {
  const [copied, setCopied] = useState(false);
  const highlighted = useMemo(() => highlight(code, language), [code, language]);

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      /* clipboard 不可用时静默忽略 */
    }
  }

  return (
    <div className="code-block">
      <header className="code-block-head">
        <span className="code-block-lang">{language || "text"}</span>
        <div className="code-block-actions">
          <button
            className={`code-block-icon${copied ? " copied" : ""}`}
            type="button"
            onClick={handleCopy}
            aria-label={copied ? "已复制" : "复制"}
            title={copied ? "已复制" : "复制"}
          >
            <Icon name={copied ? "check" : "copy"} />
          </button>
          {runnable ? (
            <button
              className={
                running ? "code-block-icon code-block-run running" : "code-block-icon code-block-run"
              }
              type="button"
              onClick={onRun}
              disabled={running}
              aria-label={running ? "正在执行" : done ? "重新执行" : "一键执行"}
              title={running ? "正在执行" : done ? "重新执行" : "一键执行"}
            >
              <Icon name="play" />
            </button>
          ) : null}
        </div>
      </header>
      <pre className="code-block-body">
        <code>{highlighted}</code>
      </pre>
    </div>
  );
}

const KEYWORDS = new Set([
  "ffmpeg",
  "ffprobe",
  "magick",
  "convert",
  "pandoc",
  "7z",
  "if",
  "else",
  "for",
  "while",
  "return",
  "function",
  "const",
  "let",
  "var",
  "true",
  "false",
  "null",
  "include",
  "int",
  "void",
  "std",
  "pub",
  "fn",
  "use",
  "match",
]);

type Token = { kind: "text" | "keyword" | "string" | "comment" | "number" | "flag"; value: string };

function highlight(source: string, language: string): ReactNode[] {
  const tokens = tokenize(source, language);
  return tokens.map((tok, i) => {
    if (tok.kind === "text") {
      return tok.value;
    }
    return (
      <span key={i} className={`syntax-${tok.kind}`}>
        {tok.value}
      </span>
    );
  });
}

function tokenize(source: string, language: string): Token[] {
  const tokens: Token[] = [];
  const commentPrefix = language === "bash" || language === "sh" || language === "powershell"
    ? "#"
    : "//";
  let i = 0;

  while (i < source.length) {
    const ch = source[i];

    // 注释（行）
    if (source.startsWith(commentPrefix, i)) {
      const newline = source.indexOf("\n", i);
      const end = newline === -1 ? source.length : newline;
      tokens.push({ kind: "comment", value: source.slice(i, end) });
      i = end;
      continue;
    }

    // 字符串
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      let j = i + 1;
      while (j < source.length && source[j] !== quote) {
        if (source[j] === "\\" && j + 1 < source.length) {
          j += 2;
          continue;
        }
        j += 1;
      }
      const end = Math.min(source.length, j + 1);
      tokens.push({ kind: "string", value: source.slice(i, end) });
      i = end;
      continue;
    }

    // 数字
    if (/[0-9]/.test(ch)) {
      let j = i + 1;
      while (j < source.length && /[0-9a-zA-Z._]/.test(source[j])) {
        j += 1;
      }
      tokens.push({ kind: "number", value: source.slice(i, j) });
      i = j;
      continue;
    }

    // CLI flag
    if (ch === "-" && (i === 0 || /\s/.test(source[i - 1])) && i + 1 < source.length) {
      let j = i + 1;
      while (j < source.length && /[A-Za-z0-9:_-]/.test(source[j])) {
        j += 1;
      }
      tokens.push({ kind: "flag", value: source.slice(i, j) });
      i = j;
      continue;
    }

    // 标识符 / 关键词
    if (/[A-Za-z_]/.test(ch)) {
      let j = i + 1;
      while (j < source.length && /[A-Za-z0-9_:]/.test(source[j])) {
        j += 1;
      }
      const word = source.slice(i, j);
      const lower = word.toLowerCase();
      tokens.push({
        kind: KEYWORDS.has(lower) ? "keyword" : "text",
        value: word,
      });
      i = j;
      continue;
    }

    tokens.push({ kind: "text", value: ch });
    i += 1;
  }

  return tokens;
}
