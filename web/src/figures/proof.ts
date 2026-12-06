// Replays conformance packets from crates/fp-conformance/fixtures/packets in the browser: the
// inputs, pandas' recorded answer, FrankenPandas' answer computed now, and each check. The build drew
// the board and the first packet, replayed by the engine at build time (_proof.ts); this wires them,
// replays that packet again in the tab, and every packet once the figure comes into view.
import { call } from "../client/engine";
import { checksHtml, compareHtml, headHtml, inputsHtml, optionsHtml, replayedAll, replayLine, replayRequest, startIndex, type Packet, type Replay } from "./_proof";
import { tableHtml } from "./_table";
import { h, latest, ms, part, status, wake } from "./lib";

declare const FP_PACKETS: string;
/** The pandas version the packets were recorded on (fixture_provenance, read at build time). */
declare const FP_PANDAS: string;

export default async function proof(el: HTMLElement) {
  const packets: Packet[] = await fetch(FP_PACKETS).then((r) => {
    if (!r.ok) throw Error(`could not fetch the packets (${r.status})`);
    return r.json();
  });
  let index = startIndex(packets);
  // The packet whose replay is on show: the build's, until another is drawn. Replaying it again
  // only updates the status line.
  let drawn = index;

  const controls = part(el, ".pk-controls");
  const [prev, next, all] = [...controls.querySelectorAll<HTMLButtonElement>("button")] as [HTMLButtonElement, HTMLButtonElement, HTMLButtonElement];
  const select = part<HTMLSelectElement>(el, ".pick");
  select.innerHTML = optionsHtml(packets, index);
  const head = part(el, ".pk-head");
  const inputs = part(el, ".pk-inputs");
  // The status line announces each replay; the tables are not a live region.
  const compare = part(el, ".pk-compare");
  const checks = part(el, ".checks");
  const line = part(el, ".checks + .status");
  // The board the build drew at the top of the figure: one square per packet.
  const board = part(el, "[data-board]");
  const okCount = part(board, "[data-ok]");
  const tally = part(board, "[data-tally]");
  const grid = part(board, ".squares");

  // One replay at a time, so a fast run of → presses ends on the packet last chosen.
  const show = latest(async (i: number) => {
    index = (i + packets.length) % packets.length;
    select.value = String(index);
    const p = packets[index]!;
    const fresh = index === drawn;
    if (!fresh) {
      head.innerHTML = headHtml(p);
      inputs.innerHTML = inputsHtml(p);
    }
    status(line, "Replaying…", "wait");
    let reply;
    try {
      reply = await call<Replay>("core", replayRequest(p));
    } catch (e) {
      compare.replaceChildren();
      checks.replaceChildren();
      drawn = -1;
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
      return;
    }
    if (!reply.ok) {
      compare.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
      checks.replaceChildren();
      drawn = -1;
      status(line, "The page could not replay this packet.", "err");
      return;
    }
    const d = reply.data;
    if (!fresh) {
      compare.innerHTML = compareHtml(d, FP_PANDAS);
      checks.innerHTML = checksHtml(d);
    }
    drawn = index;
    status(line, replayLine(d.match, ms(reply.ms)), d.match ? "ok" : "err");
  });

  // The packet last asked for, ahead of the one shown while a replay is in flight, so three quick
  // presses of → move three packets.
  let wanted = index;
  const open = (i: number) => {
    wanted = (i + packets.length) % packets.length;
    void show(wanted);
  };
  select.addEventListener("change", () => open(Number(select.value)));
  prev.addEventListener("click", () => open(wanted - 1));
  next.addEventListener("click", () => open(wanted + 1));

  // aria-disabled rather than disabled while it runs, so keyboard focus stays on the button.
  let replaying = false;
  let replayed = false;
  all.addEventListener("click", async () => {
    if (replaying) return;
    replaying = true;
    replayed = true;
    all.setAttribute("aria-disabled", "true");
    // Buttons in place of the drawn squares, the same size, so nothing moves.
    const squares = packets.map((p, i) => h("button", { type: "button", class: "sq", title: p.case_id, "aria-label": `${p.case_id}: pending`, onclick: () => open(i) }));
    grid.removeAttribute("aria-hidden");
    grid.setAttribute("role", "group");
    grid.setAttribute("aria-label", "Packets, one square each");
    grid.replaceChildren(...squares);
    let ok = 0;
    let total = 0;
    okCount.textContent = "0";
    const t0 = performance.now();
    for (let i = 0; i < packets.length; i++) {
      const reply = await call<Replay>("core", replayRequest(packets[i]!)).catch(() => null);
      const pass = Boolean(reply?.ok && reply.data.match);
      ok += pass ? 1 : 0;
      total++;
      squares[i]!.classList.add(pass ? "ok" : "bad");
      squares[i]!.setAttribute("aria-label", `${packets[i]!.case_id}: ${pass ? "matches pandas" : "differs"}`);
      okCount.textContent = String(ok);
      tally.textContent = `Replaying… ${total} of ${packets.length}`;
      if (i % 6 === 5) await new Promise((r) => requestAnimationFrame(r));
    }
    board.classList.add("done");
    tally.textContent = replayedAll(ms(performance.now() - t0));
    // The tally updates 91 times, so it is not a live region; the outcome goes to the status line.
    status(line, `Replayed all ${packets.length} packets: ${ok} match pandas.`, ok === packets.length ? "ok" : "err");
    all.removeAttribute("aria-disabled");
    replaying = false;
  });

  wake(el);
  await show(index);
  // When the figure comes into view, every packet replays once by itself, filling the board.
  const seen = new IntersectionObserver(
    (entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen.disconnect();
        if (!replaying && !replayed) all.click();
      }
    },
    { threshold: 0.35 },
  );
  seen.observe(el);
}
