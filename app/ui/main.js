// anywhere — panel logic.
// Every state change is choreographed: the orb answers first,
// then meaning follows. Quiet confirmation over spectacle.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

const el = {
  viewOnboarding: $("view-onboarding"),
  viewSetup: $("view-setup"),
  viewMain: $("view-main"),
  btnSetup: $("btn-setup"),
  orb: $("orb"),
  ping: $("orb-ping"),
  ringFill: $("ring-fill"),
  stateTitle: $("state-title"),
  stateSub: $("state-sub"),
  stateHint: $("state-hint"),
  seg: $("seg"),
  segThumb: $("seg-thumb"),
  dPower: $("d-power"),
  dLid: $("d-lid"),
  dTimer: $("d-timer"),
  warnRow: $("warn-row"),
  warnText: $("warn-text"),
  batteryLevel: $("battery-level"),
  batteryThreshold: $("battery-threshold"),
  toast: $("toast"),
};

const RING_C = 527.8; // 2πr, r = 84
const OB_KEY = "anywhere.onboarded";

let current = null;        // last Status from the backend
let selectedMins = 0;      // auto-off selection ("0" = none)
let busy = false;
let timerTotal = null;     // seconds of the running timer, for the ring
let ringTimer = null;
let entered = false;       // entrance stagger played?

/* ---------------------------------------------------------- helpers */

const TEXTS = {
  on: {
    title: "Anywhere モード",
    sub: "フタを閉じても、処理は動き続けます",
    hint: "タップでOFF・元の電源設定に戻ります",
  },
  off: {
    title: "通常モード",
    sub: "フタを閉じると、いつも通りスリープします",
    hint: "タップでON・バッテリーでも動作します",
  },
};

function fmtClock(ts) {
  const d = new Date(ts * 1000);
  return `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
}

function fmtRemaining(sec) {
  if (sec < 0) sec = 0;
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`
    : `${m}:${String(s).padStart(2, "0")}`;
}

function swapText(node, text) {
  if (node.textContent === text) return;
  node.classList.remove("swap-in");
  node.classList.add("swap-out");
  const apply = () => {
    node.textContent = text;
    node.classList.remove("swap-out");
    node.classList.add("swap-in");
  };
  node.addEventListener("animationend", apply, { once: true });
  // Fallback in case animations are disabled.
  setTimeout(() => {
    if (node.textContent !== text) apply();
  }, 260);
}

function tickValue(node, text) {
  if (node.textContent === text) return;
  node.textContent = text;
  node.classList.remove("tick");
  void node.offsetWidth; // restart animation
  node.classList.add("tick");
}

let toastTimer = null;
function toast(message) {
  el.toast.textContent = message;
  el.toast.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.toast.classList.remove("show"), 4200);
}

function errorText(e) {
  const msg = typeof e === "string" ? e : (e && e.message) || String(e);
  if (msg === "setup_required") return "先にセットアップが必要です";
  return msg;
}

/* ------------------------------------------------------- onboarding */
// A small film in four scenes. Interactive where it matters,
// skippable everywhere, and it only ever plays once.

const ob = {
  active: false,
  played: false, // auto-played once in this session?
  index: 0,
  transitioning: false,
  scenes: [],
  dots: [],

  els: {
    root: $("view-onboarding"),
    back: $("ob-back"),
    skip: $("ob-skip"),
    next: $("ob-next"),
    nextLabel: $("ob-next-label"),
    demoOrb: $("demo-orb"),
    demoPing: $("demo-ping"),
    demoValue: $("demo-value"),
  },

  start() {
    if (this.active) return;
    this.active = true;
    this.played = true;
    this.scenes = [...document.querySelectorAll(".ob-scene")];
    this.dots = [...document.querySelectorAll(".ob-dots .dot")];
    el.viewSetup.hidden = true;
    el.viewMain.hidden = true;
    this.els.root.hidden = false;
    this.go(0, true);
  },

  nextLabelText() {
    if (this.index < this.scenes.length - 1) return "次へ";
    return current && current.setup_done ? "はじめる" : "セットアップする";
  },

  go(i, immediate = false) {
    if (this.transitioning) return;
    const from = this.scenes[this.index];
    const to = this.scenes[i];
    this.index = i;

    this.dots.forEach((d, j) => d.classList.toggle("active", j === i));
    this.els.back.classList.toggle("hidden", i === 0);
    this.els.nextLabel.textContent = this.nextLabelText();

    if (immediate || from === to) {
      this.scenes.forEach((s) => s.classList.remove("active", "leave"));
      to.classList.add("active");
      return;
    }
    this.transitioning = true;
    from.classList.add("leave");
    setTimeout(() => {
      from.classList.remove("active", "leave");
      to.classList.add("active");
      this.transitioning = false;
    }, 290);
  },

  async next() {
    if (this.index < this.scenes.length - 1) {
      this.go(this.index + 1);
      return;
    }
    await this.finish(true);
  },

  async finish(runSetupIfNeeded) {
    if (busy) return;
    if (runSetupIfNeeded && current && !current.setup_done) {
      busy = true;
      this.els.next.classList.add("busy");
      try {
        current = await invoke("setup");
      } catch (e) {
        toast(errorText(e));
        return;
      } finally {
        busy = false;
        this.els.next.classList.remove("busy");
      }
    }
    localStorage.setItem(OB_KEY, "1");
    this.active = false;
    this.els.root.hidden = true;
    render();
  },

  toggleDemo() {
    const orb = this.els.demoOrb;
    const lit = orb.classList.toggle("lit");
    orb.setAttribute("aria-pressed", String(lit));
    this.els.demoPing.classList.remove("play");
    void this.els.demoPing.offsetWidth;
    this.els.demoPing.classList.add("play");
    const v = this.els.demoValue;
    v.textContent = lit ? "ブロック中" : "通常どおり";
    v.classList.toggle("on", lit);
    v.classList.remove("tick");
    void v.offsetWidth;
    v.classList.add("tick");
  },
};

ob.els.next.addEventListener("click", () => ob.next());
ob.els.skip.addEventListener("click", () => ob.finish(false));
ob.els.back.addEventListener("click", () => {
  if (ob.index > 0) ob.go(ob.index - 1);
});
ob.els.demoOrb.addEventListener("click", () => ob.toggleDemo());
document.addEventListener("keydown", (e) => {
  if (!ob.active) return;
  if (e.key === "ArrowRight") ob.next();
  if (e.key === "ArrowLeft" && ob.index > 0) ob.go(ob.index - 1);
});

/* ------------------------------------------------------------ render */

function render() {
  if (!current) return;

  // Play the film on the very first run, and again right after a fresh
  // install/update — but at most once per app session.
  if (ob.active) {
    ob.els.nextLabel.textContent = ob.nextLabelText();
    return;
  }
  if (!ob.played && (!localStorage.getItem(OB_KEY) || current.fresh_install)) {
    ob.start();
    return;
  }

  const st = current;

  // View routing (setup as the "first conversation") — except while the system
  // is actually ON. The lid override outlives the app, so after an update, or
  // if setup ever fails, routing to setup would hide the only control that
  // turns it off and leave the machine unable to sleep.
  const showSetup = !st.setup_done && !st.on;
  const target = showSetup ? el.viewSetup : el.viewMain;
  const other = showSetup ? el.viewMain : el.viewSetup;
  other.hidden = true;
  if (target.hidden) {
    target.hidden = false;
    target.classList.remove("enter");
    void target.offsetWidth;
    target.classList.add("enter");
  }
  if (showSetup) return;

  if (!entered) {
    entered = true;
    // Entrance stagger: hero first, meaning follows.
    document.querySelector(".orb-area").classList.add("reveal");
    document.querySelector(".state-block").classList.add("reveal", "d1");
    document.querySelector(".seg-row").classList.add("reveal", "d2");
    document.querySelector(".details").classList.add("reveal", "d3");
  }

  // The room answers the state.
  document.body.classList.toggle("is-on", st.on);
  document.body.classList.toggle("has-timer", !!st.timer_end);
  el.orb.setAttribute("aria-pressed", String(st.on));

  const t = st.on ? TEXTS.on : TEXTS.off;
  swapText(el.stateTitle, t.title);
  swapText(el.stateSub, t.sub);
  swapText(el.stateHint, t.hint);

  // Details.
  const pct = st.battery_percent;
  tickValue(
    el.dPower,
    pct != null ? `${st.power_source} ・ ${pct}%` : st.power_source
  );
  if (pct != null) {
    el.batteryLevel.setAttribute("width", String(Math.max(0.8, 9 * (pct / 100))));
  }

  el.dLid.classList.toggle("accent", st.on);
  tickValue(el.dLid, st.on ? "スリープしない" : "スリープする");

  renderTimer();

  // Don't fight the user while they have the picker open.
  if (document.activeElement !== el.batteryThreshold) {
    el.batteryThreshold.value = String(st.battery_threshold ?? 0);
  }

  // Quiet caution, only when it matters.
  const lowBattery =
    st.on && st.power_source === "バッテリー" && pct != null && pct < 20;
  el.warnRow.hidden = !lowBattery;
  if (lowBattery) {
    el.warnText.textContent = `バッテリー残量 ${pct}% — 電源の確保をおすすめします`;
  }
}

function renderTimer() {
  const st = current;
  clearInterval(ringTimer);
  ringTimer = null;

  if (!st.timer_end || !st.on) {
    timerTotal = null;
    el.dTimer.classList.add("dim");
    el.dTimer.classList.remove("accent");
    tickValue(el.dTimer, "なし");
    el.ringFill.style.strokeDashoffset = "0";
    return;
  }

  el.dTimer.classList.remove("dim");
  el.dTimer.classList.add("accent");

  const update = () => {
    const now = Math.floor(Date.now() / 1000);
    const remaining = st.timer_end - now;
    if (remaining <= 0) {
      tickValue(el.dTimer, "まもなくOFF");
      return;
    }
    if (timerTotal == null || remaining > timerTotal) timerTotal = remaining;
    el.dTimer.textContent = `${fmtRemaining(remaining)} ・ ${fmtClock(st.timer_end)}まで`;
    // Time drains around the hero: 1s linear steps, physically continuous.
    const frac = Math.min(1, Math.max(0, remaining / timerTotal));
    el.ringFill.style.strokeDashoffset = String(RING_C * (1 - frac));
  };
  update();
  ringTimer = setInterval(update, 1000);
}

/* ------------------------------------------------------------ actions */

async function refresh(st) {
  try {
    current = st || (await invoke("status"));
    render();
  } catch (e) {
    /* keep last known state */
  }
}

async function toggle() {
  if (busy || !current) return;
  busy = true;
  el.orb.classList.add("pending");
  try {
    const st = current.on
      ? await invoke("turn_off")
      : await invoke("turn_on", {
          durationSecs: selectedMins > 0 ? selectedMins * 60 : null,
        });
    // Ignition ping at the moment of truth.
    el.ping.classList.remove("play");
    void el.ping.offsetWidth;
    el.ping.classList.add("play");
    timerTotal = null;
    await refresh(st);
  } catch (e) {
    toast(errorText(e));
    await refresh();
  } finally {
    busy = false;
    el.orb.classList.remove("pending");
  }
}

async function selectDuration(btn) {
  const mins = Number(btn.dataset.mins);
  if (mins === selectedMins && !current?.on) return;

  selectedMins = mins;
  const items = [...el.seg.querySelectorAll(".seg-item")];
  items.forEach((b) => {
    const sel = b === btn;
    b.classList.toggle("selected", sel);
    b.setAttribute("aria-checked", String(sel));
  });
  const index = items.indexOf(btn);
  el.segThumb.style.transform = `translateX(${index * 100}%)`;

  // While ON, changing the selection re-arms the timer immediately —
  // the choice takes effect now, quietly. Re-tapping the already-selected
  // chip restarts its countdown from the top (deliberate: "another 30min").
  if (current?.on && !busy) {
    busy = true;
    try {
      const st = await invoke("turn_on", {
        durationSecs: mins > 0 ? mins * 60 : null,
      });
      timerTotal = null;
      await refresh(st);
      toast(mins > 0 ? `${fmtClock(st.timer_end)} に自動OFFします` : "自動OFFを解除しました");
    } catch (e) {
      toast(errorText(e));
    } finally {
      busy = false;
    }
  }
}

async function setBatteryThreshold() {
  const percent = Number(el.batteryThreshold.value);
  try {
    await refresh(await invoke("set_battery_threshold", { percent }));
    el.batteryThreshold.blur();
    toast(
      percent > 0
        ? `バッテリー駆動で残量が ${percent}% を下回ったら、OFF にしてスリープします`
        : "残量による自動OFFを無効にしました"
    );
  } catch (e) {
    toast(errorText(e));
    el.batteryThreshold.blur();
    await refresh();
  }
}

async function runSetup() {
  if (busy) return;
  busy = true;
  el.btnSetup.classList.add("busy");
  try {
    const st = await invoke("setup");
    await refresh(st);
  } catch (e) {
    toast(errorText(e));
  } finally {
    busy = false;
    el.btnSetup.classList.remove("busy");
  }
}

/* -------------------------------------------------------------- wire */

el.orb.addEventListener("click", toggle);
el.btnSetup.addEventListener("click", runSetup);
el.batteryThreshold.addEventListener("change", setBatteryThreshold);
el.seg.addEventListener("click", (e) => {
  const btn = e.target.closest(".seg-item");
  if (btn) selectDuration(btn);
});

// A rejected listen() means misconfigured event permissions — surface it
// instead of silently missing every update from the tray.
const onEvent = (name, handler) =>
  listen(name, handler).catch((e) => toast(errorText(e)));

onEvent("status-changed", (e) => refresh(e.payload));
onEvent("action-failed", (e) => {
  if (e.payload) toast(errorText(e.payload));
});
onEvent("notice", (e) => {
  if (e.payload) toast(String(e.payload));
});
// Tray menu: replay the tutorial on demand.
onEvent("show-onboarding", () => {
  if (!ob.active) {
    entered = false;
    ob.start();
  }
});

setInterval(() => {
  if (!busy) refresh();
}, 5000);

refresh();
