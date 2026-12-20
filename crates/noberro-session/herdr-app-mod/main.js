// The agents of a Noberro brief, the one being spoken marked as the voice reaches it.
// Noberro installs this mod, writes the brief to .state.json beside it, opens it with
// `mod.open`, and marks it inactive when the brief ends: the overlay then closes itself.
// .state.json: { "active": bool, "current": number | null,
//                "agents": [{ "project": string, "title": string, "state": string }] }

import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { appHome, readTextFile, watchFolder, closeOverlay, props, theme, checking } from "herdr";

const NAME = "noberro-brief";
const WORDS = { working: "working", blocked: "needs you", done: "finished", idle: "idle" };

function folder() {
  return `${appHome()}/mods/${NAME}`;
}

export default class VoiceBrief extends View {
  init(_props, cx) {
    this.state = null;
    this.closed = false;
    cx.spawn(async (cx) => {
      await this.load(cx);
      if (checking()) return;
      for (;;) {
        if (this.close()) return;
        try {
          await watchFolder(folder());
        } catch {
          return;
        }
        await this.load(cx);
      }
    });
    // A watch can be reclaimed while idle; a slow re-read keeps the mark moving regardless.
    cx.timer.every(1000, (cx) => {
      if (!checking() && !this.closed) this.load(cx).then(() => this.close());
    });
  }

  async load(cx) {
    const text = await readTextFile(`${folder()}/.state.json`).catch(() => null);
    let state = null;
    try {
      state = text ? JSON.parse(text) : null;
    } catch {
      state = null;
    }
    if (JSON.stringify(state) !== JSON.stringify(this.state)) {
      this.state = state;
      cx.notify();
    }
  }

  // The brief is over: close this overlay once.
  close() {
    if (this.closed || this.state?.active !== false) return this.closed;
    this.closed = true;
    const overlay = props()?.overlay;
    if (overlay) closeOverlay(overlay);
    return true;
  }

  row(t, agent, index, current) {
    const here = index === current;
    const color = t[agent.state] ?? t.dim;
    return h_flex()
      .id(`agent-${index}`)
      .w_full()
      .px(10)
      .py(5)
      .gap(8)
      .items_center()
      .rounded(6)
      .when(here, (el) => el.bg(t.selected))
      .child(div().w(10).flex_none().text_color(color).child(agent.state === "idle" ? "○" : "●"))
      .child(
        v_flex()
          .flex_1()
          .min_w(0)
          .child(div().truncate().font_semibold().text_color(here ? t.foreground : t.muted).child(agent.project || ""))
          .when(Boolean(agent.title), (el) => el.child(div().truncate().text_size(11).text_color(t.dim).child(agent.title))),
      )
      .child(div().flex_none().text_size(11).text_color(color).child(WORDS[agent.state] ?? agent.state ?? ""));
  }

  render() {
    const t = theme();
    const agents = Array.isArray(this.state?.agents) ? this.state.agents : [];
    const current = typeof this.state?.current === "number" ? this.state.current : null;
    return v_flex()
      .size_full()
      .p(8)
      .gap(2)
      .bg(t.surface)
      .text_size(12)
      .child(div().px(10).pb(4).text_size(11).text_color(t.dim).child(agents.length === 1 ? "1 agent" : `${agents.length} agents`))
      .children(agents.map((agent, index) => this.row(t, agent, index, current)));
  }
}
