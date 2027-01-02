// "Pause before opening": the countdown before a chosen website or app opens. The
// block page shows this instead of its own content when its address says `mode=pause`.
// The look and timing are those of BreathingView.swift and BreathingRings.swift.
//
// When the countdown is over the page marks its own address with `#open=<time>`.
// Blocker reads that and sends the tab on to the site (src/opening_pause.rs).

window.showPause = (params) => {
  const TEXTS = {
    en: {
      message: "What's your intention?",
      after: (name, when) => `After the countdown, ${name} opens. You'll be reminded to breathe again ${when}.`,
      minutes: (n) => (n === 1 ? "in 1 minute" : `in ${n} minutes`),
      tomorrow: "tomorrow",
      notNow: "Not now",
      declined: "Well done. You're in control.",
      canWait: (site) => `${site} can wait.`,
      open: (site) => `Open ${site}`,
      left: (n) => `${n} seconds left`,
    },
    da: {
      message: "Hvad er din intention?",
      after: (name, when) => `Efter nedtællingen åbner ${name}. Du bliver mindet om at trække vejret igen ${when}.`,
      minutes: (n) => (n === 1 ? "om 1 minut" : `om ${n} minutter`),
      tomorrow: "i morgen",
      notNow: "Ikke nu",
      declined: "Godt gået. Du er i kontrol.",
      canWait: (site) => `${site} kan vente.`,
      open: (site) => `Åbn ${site}`,
      left: (n) => `${n} sekunder tilbage`,
    },
    zh: {
      message: "你想做什么？",
      after: (name, when) => `倒计时结束后会打开 ${name}。${when}会再次提醒你深呼吸。`,
      minutes: (n) => `${n} 分钟后`,
      tomorrow: "明天",
      notNow: "现在不",
      declined: "做得好，你说了算。",
      canWait: (site) => `${site} 可以等一等。`,
      open: (site) => `打开 ${site}`,
      left: (n) => `还剩 ${n} 秒`,
    },
  };
  const language = (params.get("lang") || navigator.language || "en").slice(0, 2).toLowerCase();
  const text = TEXTS[language] || TEXTS.en;
  const seconds = Math.max(1, Number(params.get("seconds")) || 10);
  const again = Number(params.get("again"));
  const url = params.get("u") || "";
  let site = params.get("app") || url;
  try {
    site = new URL(url).hostname.replace(/^www\./, "");
  } catch {
    // An app, or shown as it is.
  }

  const byId = (id) => document.getElementById(id);
  document.documentElement.lang = language;
  document.title = site;
  document.body.classList.add("pause-mode");
  byId("pause").hidden = false;
  // Otherwise a new window puts its focus ring on the button.
  byId("pause").focus();
  byId("pause-message").textContent = params.get("message") || text.message;
  byId("pause-after").textContent = text.after(site, again > 0 ? text.minutes(again) : text.tomorrow);
  byId("pause-not-now").textContent = text.notNow;

  const rings = [...document.querySelectorAll("#pause-rings circle")];
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  // Whole breaths, so that it always ends breathed out.
  const breath = seconds / Math.max(1, Math.round(seconds / 9));
  const ease = (x) => (1 - Math.cos(Math.PI * x)) / 2;
  const air = (elapsed) => {
    if (elapsed >= seconds) return 0;
    const position = (Math.max(0, elapsed) / breath) % 1;
    return position < 0.48 ? ease(Math.min(1, position / 0.42)) : 1 - ease((position - 0.48) / 0.52);
  };

  let start = null;
  let finished = false;

  function draw() {
    if (finished || start === null) return;
    const elapsed = (performance.now() - start) / 1000;
    const left = Math.max(0, Math.ceil(seconds - elapsed));
    const count = byId("pause-count");
    if (count.textContent !== String(left)) {
      count.textContent = String(left);
      count.setAttribute("aria-label", text.left(left));
    }
    rings.forEach((ring, step) => {
      const full = air(still ? breath * 0.21 : elapsed - step * 0.18);
      ring.setAttribute("r", String(64 + step * 10 + full * (26 + step * 22 + step * step * 3)));
    });
    if (elapsed >= seconds) finish();
    else requestAnimationFrame(draw);
  }

  function finish() {
    finished = true;
    history.replaceState(history.state, "", `#open=${Date.now()}`);
    // Blocker opens the site within a second or two. If it is not running,
    // nothing holds the site back, so offer the way on.
    setTimeout(() => {
      const link = byId("pause-after");
      link.replaceChildren(Object.assign(document.createElement("a"), { href: url, textContent: text.open(site) }));
    }, 8000);
  }

  // The countdown only runs while it is looked at, and leaving starts it over,
  // so it can't be sat out in another tab.
  function lookedAt() {
    if (finished) return;
    if (document.hidden) {
      start = null;
    } else if (start === null) {
      start = performance.now();
      requestAnimationFrame(draw);
    }
  }
  document.addEventListener("visibilitychange", lookedAt);
  lookedAt();

  // It stays up. The browser's own Back button still leads to the site, and
  // from there to a new countdown.
  // An app's window moves along with its countdown (src/app_pause/drag.rs).
  if (params.has("app")) addEventListener("mousedown", (event) => {
    if (event.button === 0 && !event.target.closest("button")) location.href = "blocker-drag:";
  });
  addEventListener("keydown", (event) => {
    if (event.key === "Escape") byId("pause-not-now").click();
  });
  byId("pause-not-now").addEventListener("click", () => {
    finished = true;
    history.replaceState(history.state, "", "#declined");
    document.body.classList.add("pause-declined");
    byId("pause-message").textContent = text.declined;
    byId("pause-after").textContent = text.canWait(site);
    byId("pause-not-now").hidden = true;
    rings.forEach((ring, step) => ring.setAttribute("r", String(64 + step * 20)));
  });
};
