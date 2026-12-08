import { createResource, Show, type JSX } from "solid-js";

import { rawText } from "../../api/preview";
import { describePreviewFailure } from "./preview";
import styles from "./TextPreview.module.scss";

export interface TextPreviewProps {
  /** The file to read, as a drive path. */
  path: string;
}

/** The fetcher's answer: text, or the reason there is none. */
type Outcome = { ok: true; body: string } | { ok: false; message: string };

/**
 * 文本预览 — the body of a file, as text, in a `<pre>`.
 *
 * The bytes come from `/api/raw`, the one endpoint that answers `text/plain` and caps the read at
 * 1 MiB. The cap is the point: a preview that streamed a 2 GB log would hang the tab, so the server
 * refuses and this panel says 文件过大.
 *
 * The body is rendered as a **text node**, which is what `<pre>{text}</pre>` is in Solid — no
 * `innerHTML`, no `dangerouslySetInnerHTML`. A `.html` file in someone's drive is untrusted content,
 * and the backend already downgrades a scriptable type to `text/plain`; printing its markup as literal
 * text is the matching half of that decision, and it is why this panel is a wall of source rather than
 * a rendered page.
 *
 * The fetch never rejects: a failure becomes a value, so an unreadable file is a rendered sentence
 * rather than an error thrown into Solid's error boundary (and, in dev, into the console as unhandled).
 */
export function TextPreview(props: TextPreviewProps): JSX.Element {
  // Keyed on the path: a new file refetches, and a result that arrives after the path changed is
  // discarded by the resource rather than painted over the next file.
  const [outcome] = createResource(() => props.path, async (path: string): Promise<Outcome> => {
    try {
      return { ok: true, body: await rawText(path) };
    } catch (reason: unknown) {
      return { ok: false, message: describePreviewFailure(reason) };
    }
  });

  return (
    <div class={styles.box}>
      {/*
       * One branch, not two: a resource keeps its previous value while a new source is in flight, so
       * "loading" and "have a result" are both true at once when the preview moves from one file to
       * another. Showing the spinner in that moment would leave the previous file's text on screen under
       * it, so the loading test wins and the old body is simply not rendered.
       */}
      <Show when={!outcome.loading && outcome()} keyed>
        {(result) =>
          result.ok ? (
            /* A text node, never markup. */
            <pre class={styles.text}>{result.body}</pre>
          ) : (
            <p class={styles.error} role="alert">
              {result.message}
            </p>
          )
        }
      </Show>

      <Show when={outcome.loading}>
        <p class={styles.note}>加载中…</p>
      </Show>
    </div>
  );
}
