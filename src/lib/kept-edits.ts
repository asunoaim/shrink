// Highlights kept for this session, so opening another recording never loses them.

import type { ClipInfo } from "./api";
import type { History } from "./history";
import type { Section } from "./sections";

export type Edits = { sections: Section[]; selected: number | null; history: History };

/** A recording replaced by another file under the same name starts fresh. */
export const editsKey = (info: Pick<ClipInfo, "path" | "sizeBytes" | "duration">) =>
  JSON.stringify([info.path.toLowerCase(), info.sizeBytes, info.duration]);
