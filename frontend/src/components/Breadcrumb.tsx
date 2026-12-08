import { For, Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";

import { breadcrumbSegments, encodeApiPath } from "../lib/path";
import styles from "./Breadcrumb.module.scss";

export interface BreadcrumbProps {
  /** The drive path on screen, as the store holds it (decoded). */
  path: string;
}

/**
 * 面包屑 — the chain of directories from the root down to the one on screen.
 *
 * Every crumb is a real link, so a drive path stays a URL: refresh, back/forward and copy-the-address
 * all work without this component knowing anything about the router. The href is the *encoded* path,
 * because the splat param comes back still encoded and `decodeSplatParam` is written to be its
 * inverse — a link built from the raw name would break on a `#`, a `?` or a space.
 *
 * The last crumb is the directory already on screen, so it is plain text: linking to the page you are
 * on only invites a reload.
 */
export function Breadcrumb(props: BreadcrumbProps): JSX.Element {
  const crumbs = () => breadcrumbSegments(props.path);
  const isLast = (index: number) => index === crumbs().length - 1;

  return (
    <nav class={styles.nav} aria-label="路径">
      <ol class={styles.list}>
        <For each={crumbs()}>
          {(crumb, index) => (
            <li class={styles.item}>
              <Show when={isLast(index())} fallback={<Crumb crumb={crumb} />}>
                <span class={styles.current}>{crumb.name}</span>
              </Show>
            </li>
          )}
        </For>
      </ol>
    </nav>
  );
}

/** One clickable step, with the separator that follows it. */
function Crumb(props: { crumb: { name: string; path: string } }): JSX.Element {
  return (
    <>
      <A class={styles.link} href={encodeApiPath(props.crumb.path)}>
        {props.crumb.name}
      </A>
      <span class={styles.sep} aria-hidden="true">
        /
      </span>
    </>
  );
}
