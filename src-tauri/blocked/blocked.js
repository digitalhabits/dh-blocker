// Populates the blocked-page UI from URL params set by background.js.
//
// Lives in a separate file (not inlined into blocked.html) so it satisfies
// the MV3 default CSP `script-src 'self'`; inline scripts in extension
// pages are blocked outright, which would leave the pill, countdown, and
// source/start/end rows permanently empty even when data was available.
//
// All fields may be absent (pre-1.x native host, or an edge case where
// the URL matches the flat blocklist but no block metadata is available)
// and the page degrades gracefully.

(() => {
  // Chromium reports the destination URL while the previous page is still
  // asking whether to leave. Only this document can acknowledge its load.
  // Replacing the fragment preserves the browser's existing Back entry.
  if (location.protocol === "file:" && location.hash === "#pending") {
    history.replaceState(history.state, "", "#loaded");
  }

  const params = new URLSearchParams(location.search);

  // The block is over: back past this page and the block page before it. If there is
  // nothing there, open the site by its address.
  if (params.has("back")) {
    const site = params.get("u") || "";
    if (/^https?:/i.test(site)) setTimeout(() => location.replace(site), 3000);
    history.go(-2);
  }

  if (params.get("popup") === "1") {
    document.body.classList.add("popup-mode");
  }

  if (params.get("mode") === "pause" && window.showPause) {
    window.showPause(params);
    return;
  }

  const originalUrl = params.get("u") || "";
  // Set on the cover over a blocked full-screen app (src/allow_shield.rs).
  const app = params.get("app");
  const blocklistId = params.get("id");
  const blocklistName = params.get("name");
  const blockMode = params.get("mode");
  const emoji = params.get("emoji");
  const color = params.get("color");
  const source = params.get("source");
  const endsAt = parseIntOrNull(params.get("endsAt"));
  const startedAt = parseIntOrNull(params.get("startedAt"));

  function parseIntOrNull(raw) {
    if (!raw) return null;
    const n = Number(raw);
    return Number.isFinite(n) ? n : null;
  }

  function setText(id, text) {
    const el = document.getElementById(id);
    if (el) el.textContent = text;
  }

  function show(id) {
    const el = document.getElementById(id);
    if (el) el.hidden = false;
  }

  const TEXTS = {
    en: {
      heading: "Blocked by Digital Habits: Blocker",
      siteBlocked: "This site is on your current blocklist.",
      siteNotAllowed: "This site isn't one of the ones you've allowed yourself to use.",
      appBlocked: (name) => `${name} is on your current blocklist.`,
      appNotAllowed: (name) => `${name} isn't one of the apps you've allowed yourself to use.`,
      site: "Site",
      app: "App",
      reason: "Reason",
      scheduled: "On schedule",
      manual: "Manual block",
      ends: "Ends",
      endsIn: "Ends in",
      now: "now",
      whenTurnedOff: "when turned off",
      at: (time) => ` · at ${time}`,
      started: "Started",
      madeWith: "Made with",
      by: "by",
    },
    da: {
      heading: "Blokeret af Digital Habits: Blocker",
      siteBlocked: "Denne hjemmeside er på din nuværende blokeringsliste.",
      siteNotAllowed: "Denne hjemmeside er ikke en af dem, du har givet dig selv lov til at bruge.",
      appBlocked: (name) => `${name} er på din nuværende blokeringsliste.`,
      appNotAllowed: (name) => `${name} er ikke en af de apps, du har givet dig selv lov til at bruge.`,
      site: "Hjemmeside",
      app: "App",
      reason: "Årsag",
      scheduled: "Efter skema",
      manual: "Startet manuelt",
      ends: "Slutter",
      endsIn: "Slutter om",
      now: "nu",
      whenTurnedOff: "når den slås fra",
      at: (time) => ` · kl. ${time}`,
      started: "Startet",
      madeWith: "Lavet med",
      by: "af",
    },
    zh: {
      heading: "已被 Digital Habits: Blocker 屏蔽",
      siteBlocked: "此网站在你当前的屏蔽列表中。",
      siteNotAllowed: "此网站不在你允许自己使用的网站之中。",
      appBlocked: (name) => `${name} 在你当前的屏蔽列表中。`,
      appNotAllowed: (name) => `${name} 不在你允许自己使用的应用之中。`,
      site: "网站",
      app: "应用",
      reason: "原因",
      scheduled: "按日程",
      manual: "手动屏蔽",
      ends: "结束",
      endsIn: "剩余时间",
      now: "现在",
      whenTurnedOff: "关闭屏蔽时",
      at: (time) => ` · ${time} 结束`,
      started: "开始时间",
      madeWith: "用",
      by: "制作，",
    },
  };
  const language = (params.get("lang") || navigator.language || "en").slice(0, 2).toLowerCase();
  const text = TEXTS[language] || TEXTS.en;
  document.documentElement.lang = TEXTS[language] ? language : "en";
  document.title = text.heading;
  setText("heading", text.heading);
  const allowOnly = blockMode === "allowlist";
  if (app) {
    setText("subtitle", allowOnly ? text.appNotAllowed(app) : text.appBlocked(app));
  } else {
    setText("subtitle", allowOnly ? text.siteNotAllowed : text.siteBlocked);
  }
  setText("url-label", app ? text.app : text.site);
  setText("source-label", text.reason);
  setText("ends-label", text.endsIn);
  setText("started-label", text.started);
  setText("footer-made-with", text.madeWith);
  setText("footer-by", text.by);
  const orgLink = document.getElementById("footer-org-link");
  if (language === "da") {
    orgLink.textContent = "digitalevaner.dk";
    orgLink.href = "https://digitalevaner.dk";
  }
  // A link on the cover would lead away from the block.
  if (app) orgLink.replaceWith(orgLink.textContent);

  // ---- Blocklist pill -------------------------------------------------
  if (blocklistName) {
    setText("pill-name", blocklistName);
    const emojiEl = document.getElementById("pill-emoji");
    if (emoji) {
      emojiEl.textContent = emoji;
    } else {
      emojiEl.remove();
    }
    if (color) {
      const pill = document.getElementById("pill");
      pill.style.setProperty("--pill-bg", color);
      // Pick legible text color for the supplied background. Most
      // blocklist colors in ReDD Blocker are pastel so black text is the
      // safer default; we only force white when the color is genuinely
      // dark.
      pill.style.setProperty("--pill-text", textColorFor(color));
    }
    show("pill-wrap");
  }

  function textColorFor(hex) {
    try {
      const rgb = hexToRgb(hex);
      if (!rgb) return "#fff";
      // Rec. 709 relative luminance approximation.
      const l = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
      // Dark text uses --redd-navy for parity with the rest of the
      // ReDD design language (matches redd-block + extension popup).
      return l > 150 ? "#1e2d3e" : "#fff";
    } catch {
      return "#fff";
    }
  }

  function hexToRgb(hex) {
    const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(hex);
    if (!m) return null;
    let h = m[1];
    if (h.length === 3) h = h.split("").map((c) => c + c).join("");
    return {
      r: parseInt(h.slice(0, 2), 16),
      g: parseInt(h.slice(2, 4), 16),
      b: parseInt(h.slice(4, 6), 16),
    };
  }

  // ---- URL detail -----------------------------------------------------
  if (app) {
    const value = document.getElementById("url-value");
    value.textContent = app;
    value.classList.remove("mono");
  } else if (originalUrl) {
    // Show the hostname + path, not the raw query-encoded string.
    try {
      const u = new URL(originalUrl);
      setText("url-value", u.hostname + (u.pathname === "/" ? "" : u.pathname));
      document.getElementById("url-value").title = originalUrl;
    } catch {
      setText("url-value", originalUrl);
    }
  } else {
    document.getElementById("row-url").hidden = true;
  }

  // ---- Source (manual vs schedule) ------------------------------------
  if (source === "schedule") {
    setText("source-value", text.scheduled);
    show("row-source");
  } else if (source === "manual" || source === "activeBlock") {
    setText("source-value", text.manual);
    show("row-source");
  }

  // ---- Countdown ------------------------------------------------------
  // Live countdown that re-renders every second. If the native host
  // hasn't pushed an updated block yet when the window expires, the
  // extension will redirect us away on the next refresh anyway.
  const countdownEl = document.getElementById("countdown");
  const endsAtSuffix = document.getElementById("ends-at-suffix");
  const ALWAYS_ON_CUTOFF_MS = Date.UTC(9999, 0, 1);

  function formatHms(ms) {
    if (ms < 0) ms = 0;
    const totalSec = Math.round(ms / 1000);
    const h = Math.floor(totalSec / 3600);
    const m = Math.floor((totalSec % 3600) / 60);
    const s = totalSec % 60;
    if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
    if (m > 0) return `${m}m ${String(s).padStart(2, "0")}s`;
    return `${s}s`;
  }

  function formatClock(unixMs) {
    try {
      return new Date(unixMs).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return "";
    }
  }

  const renderCountdown = () => {
    const remainingMs = endsAt - Date.now();
    const always = endsAt >= ALWAYS_ON_CUTOFF_MS;
    const counting = !always && remainingMs > 0;
    setText("ends-label", counting ? text.endsIn : text.ends);
    countdownEl.textContent = always ? text.whenTurnedOff : counting ? formatHms(remainingMs) : text.now;
    endsAtSuffix.textContent = counting ? text.at(formatClock(endsAt)) : "";
  };
  if (endsAt) {
    show("row-ends");
    renderCountdown();
    setInterval(renderCountdown, 1000);
  }

  // ---- Started-at -----------------------------------------------------
  if (startedAt) {
    setText("started-value", formatClock(startedAt));
    show("row-started");
  }

  // Keep the `blocklistId` around for anyone wiring richer behavior on
  // top (e.g. an override link). Currently unused by the UI.
  void blocklistId;

  // If nothing inside `.details` ended up visible (e.g. user opened
  // blocked.html directly without any query params while previewing),
  // hide the whole container so we don't show an empty bordered gap.
  const detailsEl = document.querySelector(".details");
  const hasVisibleRow = Array.from(
    detailsEl.querySelectorAll(".detail-row")
  ).some((row) => !row.hidden);
  if (!hasVisibleRow) detailsEl.hidden = true;
})();
