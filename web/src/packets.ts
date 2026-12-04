// The conformance packets the proof figure can replay: every packet of the operations the page's
// engine implements (engine/src/replay.rs) that sets only the fields it reads. The rest of the
// corpus runs in the CI harness.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { packetFiles, repoRoot } from "./facts";
import { replayFields, replayOps } from "./samples";

export interface Packet {
  packet_id: string;
  case_id: string;
  mode: string;
  operation: string;
  [k: string]: unknown;
}

export function selectPackets(): Packet[] {
  const dir = join(repoRoot, "crates/fp-conformance/fixtures/packets");
  const ops = new Set(replayOps);
  const out: Packet[] = [];
  for (const f of packetFiles) {
    const p = JSON.parse(readFileSync(join(dir, f), "utf8")) as Packet;
    if (!ops.has(p.operation)) continue;
    if (Object.entries(p).some(([k, v]) => !replayFields.has(k) && v !== null)) continue;
    // join_type='cross' with keys is rejected by the harness's argument check, which the page does not carry.
    if (p.join_type === "cross" && p.merge_on) continue;
    delete p.fixture_provenance;
    delete p.oracle_source;
    delete p.requirement_level;
    out.push(p);
  }
  return out.sort((a, b) => replayOps.indexOf(a.operation) - replayOps.indexOf(b.operation) || a.case_id.localeCompare(b.case_id));
}
