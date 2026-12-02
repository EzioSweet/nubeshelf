import type { JSX } from "solid-js";

import { previewUrl } from "../../api/preview";
import styles from "./PdfPreview.module.scss";

export interface PdfPreviewProps {
  /** The document to show, as a drive path. */
  path: string;
}

/**
 * PDF 内嵌预览 — an `<iframe>` on `/api/preview`.
 *
 * `/api/preview` and not `/api/stream`, and that choice is load-bearing: the preview endpoint is
 * **always proxied**, forces `Content-Disposition: inline`, and sets the content type from the file's
 * extension. A redirect (the default stream mode) hands Microsoft's headers to the browser instead,
 * and those are `attachment` with a generic type — which downloads the file rather than showing it.
 *
 * The frame is deliberately unsandboxed. Task 11's ruling: browsers implement a sandboxed response by
 * disallowing plugin content, so a `sandbox` CSP on a PDF stops Chrome's own viewer from painting it.
 * The endpoint therefore ships the policy without `sandbox` for a PDF, and the document renders in a
 * frame that is still a distinct origin-context for script purposes.
 *
 * There is no load-failure signal available here: an `<iframe>` gives the parent no error event, and
 * reading its document is cross-origin work this app has no reason to do. A locked or missing file
 * shows whatever the browser paints for the error response (the envelope's text, in practice) — stated
 * here so nobody adds a spinner that can never turn red.
 */
export function PdfPreview(props: PdfPreviewProps): JSX.Element {
  return (
    <div class={styles.box}>
      <iframe class={styles.frame} src={previewUrl(props.path)} title={props.path} />
    </div>
  );
}
