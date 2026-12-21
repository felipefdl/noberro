const menu = document.querySelector<HTMLButtonElement>(".menu-toggle");
if (menu) {
  menu.hidden = false;
  const close = () => menu.setAttribute("aria-expanded", "false");
  menu.addEventListener("click", () => {
    menu.setAttribute("aria-expanded", String(menu.getAttribute("aria-expanded") !== "true"));
  });
  document.addEventListener("click", (event) => {
    if (event.target instanceof Node && !menu.contains(event.target)) close();
  });
  document.addEventListener("focusin", (event) => {
    if (event.target instanceof Element && !event.target.closest("#navigation, .menu-toggle")) close();
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && menu.getAttribute("aria-expanded") === "true") {
      close();
      menu.focus();
    }
  });
}

const notice = document.querySelector("#notice");
let timeout: number;
function notify(message: string) {
  if (!notice) return;
  window.clearTimeout(timeout);
  notice.textContent = message;
  timeout = window.setTimeout(() => {
    notice.textContent = "";
  }, 2600);
}

const command = document.querySelector("#command");
if (command) {
  const selectCommand = () => {
    command.scrollIntoView({ block: "center" });
    window.getSelection()?.selectAllChildren(command);
    notify("Copy the selected command to install with Homebrew.");
  };
  for (const button of document.querySelectorAll<HTMLButtonElement>("[data-copy]")) {
    button.hidden = false;
    button.addEventListener("click", () => {
      if (!navigator.clipboard) {
        selectCommand();
        return;
      }
      navigator.clipboard.writeText(command.textContent.trim()).then(() => {
        notify("Homebrew command copied");
      }, selectCommand);
    });
  }
}

const audio = document.querySelector("audio");
const player = document.querySelector<HTMLElement>(".player");
const play = document.querySelector<HTMLButtonElement>("#play");
const playLabel = play?.querySelector("span");
const mute = document.querySelector<HTMLButtonElement>("#mute");
const clock = document.querySelector("#clock");
const seek = document.querySelector<HTMLInputElement>(".track input");
const wave = document.querySelector<SVGSVGElement>(".track svg");

// Each digit is 1/24 second of the recorded voice, from silence (0) to peak (9).
// Keep the seek bar, speaker handoffs and live meter on the same timeline.
function drawWaveform(svg: SVGSVGElement) {
  let offset = 0;
  const turns = Array.from(document.querySelectorAll<HTMLElement>(".transcript [data-levels]"), (line) => {
    const levels = line.dataset.levels ?? "";
    const microphone = line.classList.contains("question");
    const speaker = line.querySelector(".speaker");
    const start = offset;
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    let bars = "";
    for (let i = 0; i < levels.length; i += 4) {
      const count = Math.min(4, levels.length - i);
      let energy = 0;
      for (let j = i; j < i + count; j++) {
        energy += Number(levels[j]) ** 2;
      }
      // Scale mean square energy to 18 units, including a partial final bar.
      const height = Math.round((energy * 18) / (count * 9 ** 2));
      bars += `M${start + i + count / 2} ${20 - height}v${2 * height}`;
    }
    path.setAttribute("d", bars);
    path.setAttribute("stroke", microphone ? "var(--you)" : "var(--mint)");
    svg.append(path);
    offset += levels.length;
    return { line, levels, start, microphone, speaker };
  });
  svg.setAttribute("viewBox", `0 0 ${offset} 40`);
  return turns;
}

// A continuous trace for the microphone, vertical bars for Noberro's voice mark.
function voiceTrace(levels: string, index: number, microphone: boolean) {
  let trace = microphone ? "M0 10" : "";
  for (let i = 0; i < 10; i++) {
    const amplitude = Number(levels[index - i] ?? 0);
    if (microphone) {
      trace += `s2 ${i % 2 ? amplitude : -amplitude} 4 0`;
    } else {
      const x = 38 - i * 4;
      trace += `M${x} ${10 - amplitude}v${amplitude * 2}`;
    }
  }
  return trace;
}

if (audio && player && play && playLabel && mute && clock && seek && wave) {
  const turns = drawWaveform(wave);
  const motion = matchMedia("(prefers-reduced-motion: no-preference)");
  const meter = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const trace = document.createElementNS("http://www.w3.org/2000/svg", "path");
  meter.setAttribute("viewBox", "0 0 40 20");
  meter.setAttribute("aria-hidden", "true");
  meter.classList.add("meter");
  meter.append(trace);
  let current: (typeof turns)[number] | undefined;
  let frame = 0;
  let lastSample = -1;
  audio.controls = false;
  player.hidden = false;

  const render = () => {
    const position = audio.currentTime;
    const sample = Math.floor(position * 24);
    player.style.setProperty("--played", `${(position / Number(seek.max)) * 100}%`);
    if (sample === lastSample) return;
    lastSample = sample;
    const turn = turns.findLast(({ start }) => start <= sample);
    if (!turn) return;
    if (turn !== current) {
      current?.line.removeAttribute("aria-current");
      current = turn;
      current.line.setAttribute("aria-current", "true");
      current.speaker?.append(meter);
    }
    if (motion.matches) {
      trace.setAttribute("d", voiceTrace(turn.levels, sample - turn.start, turn.microphone));
    }
  };

  const animate = () => {
    render();
    frame = requestAnimationFrame(animate);
  };

  const update = () => {
    const duration = Number(seek.max);
    const position = audio.currentTime;
    const remaining = Math.round(duration - position);
    clock.textContent = `0:${String(remaining).padStart(2, "0")}`;
    if (!frame) render();
    seek.valueAsNumber = position;
    const speaker = current?.speaker?.textContent.trim();
    seek.setAttribute("aria-valuetext", `${Math.round(position)} of ${Math.round(duration)} seconds, ${speaker}`);
    player.classList.toggle("started", position > 0 && !audio.ended);
    const action = audio.ended ? "Replay" : audio.paused ? "Play demo" : "Pause";
    if (playLabel.textContent !== action) {
      playLabel.textContent = action;
      play.setAttribute("aria-label", action);
      player.classList.toggle("playing", !audio.paused);
    }
  };

  audio.addEventListener("loadedmetadata", () => {
    seek.max = String(audio.duration);
    update();
  });
  audio.addEventListener("playing", () => {
    if (!frame) animate();
  });
  const stopAnimation = () => {
    cancelAnimationFrame(frame);
    frame = 0;
    update();
  };
  audio.addEventListener("waiting", stopAnimation);
  audio.addEventListener("timeupdate", update);
  audio.addEventListener("play", update);
  audio.addEventListener("pause", stopAnimation);
  audio.addEventListener("ended", update);
  play.addEventListener("click", () => {
    if (!audio.paused) {
      audio.pause();
      return;
    }
    audio.play().catch((error: unknown) => {
      if (error instanceof DOMException && error.name === "AbortError") return;
      notify("Audio couldn't play. Read the transcript below the player.");
    });
  });
  mute.addEventListener("click", () => {
    audio.muted = !audio.muted;
    mute.setAttribute("aria-label", audio.muted ? "Unmute" : "Mute");
  });
  seek.addEventListener("input", () => {
    audio.currentTime = seek.valueAsNumber;
    update();
  });
  update();
}
