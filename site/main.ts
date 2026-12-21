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
const transcript = document.querySelector(".transcript");

if (audio && player && play && playLabel && mute && clock && seek && transcript) {
  audio.controls = false;
  player.hidden = false;

  const update = () => {
    const duration = Number.isFinite(audio.duration) ? audio.duration : Number(seek.max);
    const position = audio.currentTime;
    const remaining = Math.round(duration - position);
    clock.textContent = `0:${String(remaining).padStart(2, "0")}`;
    seek.valueAsNumber = position;
    seek.setAttribute("aria-valuetext", `${Math.round(position)} of ${Math.round(duration)} seconds`);
    player.style.setProperty("--played", `${(position / duration) * 100}%`);
    // Switch exchanges in the silence before the second question.
    transcript.classList.toggle("follow-up", position >= 6.5);
    const action = audio.ended ? "Replay" : audio.paused ? "Play demo" : "Pause";
    if (playLabel.textContent !== action) {
      playLabel.textContent = action;
      play.setAttribute("aria-label", action);
      play.classList.toggle("playing", !audio.paused);
    }
  };

  audio.addEventListener("timeupdate", update);
  audio.addEventListener("play", update);
  audio.addEventListener("pause", update);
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
