/**
 * The snapshot body the state endpoints take (spec §6.8), and the one way to build it from a listing entry.
 *
 * Both `POST /api/favorites` and `POST /api/recent` accept the same four fields — the backend decodes one
 * `ItemBody` for both (`src/web/api.rs`) — so there is one builder, and the type it returns lives in
 * `types.ts` with the rest of the wire shapes.
 *
 * The `itemId` is the OneDrive item id, and it is the only key the server knows. `path` is a *snapshot*:
 * display and navigation, nothing more. Spec §6.8 accepts the consequence — a file renamed after it was
 * favourited keeps its old path in the row, so clicking it lands on a 404. That is the design, not a bug
 * to paper over here.
 */

import { normalizeDrivePath } from "../lib/path";
import type { Item, ItemSnapshot } from "../types";

/**
 * The row to send for a listing entry opened at `path`.
 *
 * `kind` is the listing's kind (`folder|image|video|audio|file`). The wire type is a free string — the
 * backend stores whatever it is sent — so the panels can render an icon from it later without a second
 * lookup, and a kind the backend has never heard of would still round-trip.
 *
 * `path` is normalised so the root is `/` rather than `""`: an empty path renders as a blank row and
 * navigates nowhere, and a favourited drive root is a perfectly ordinary thing to have saved.
 */
export function itemSnapshot(item: Item, path: string): ItemSnapshot {
  return {
    itemId: item.id,
    name: item.name,
    path: normalizeDrivePath(path),
    kind: item.kind,
  };
}
