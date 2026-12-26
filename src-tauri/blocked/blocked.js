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
  if (params.get("popup") === "1") {
    document.body.classList.add("popup-mode");
  }

  const originalUrl = params.get("u") || "";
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

  const da = (navigator.language || "").toLowerCase().startsWith("da");
  const subtitleEl = document.getElementById("subtitle");
  if (subtitleEl) {
    if (blockMode === "allowlist") {
      subtitleEl.textContent = da
        ? "Denne hjemmeside er ikke en af dem, du har givet dig selv lov til at bruge."
        : "This site isn't one of the ones you've allowed yourself to use.";
    } else {
      subtitleEl.textContent = da
        ? "Denne hjemmeside er på din nuværende blokeringsliste."
        : "This site is on your current blocklist.";
    }
  }

  if (da) {
    setText("footer-made-with", "Lavet med");
    setText("footer-by", "af");
    const orgLink = document.getElementById("footer-org-link");
    if (orgLink) {
      orgLink.textContent = "digitalevaner.dk";
      orgLink.href = "https://digitalevaner.dk";
    }
  }

  // ---- Classroom ------------------------------------------------------
  // A block that comes from a classroom speaks about the lesson: which
  // classroom blocks the site and when it ends. No space pill, no start time.
  if (source === "classroom") {
    let site = originalUrl;
    try {
      site = new URL(originalUrl).hostname.replace(/^www\./, "");
    } catch {
      // Keep whatever was passed; an unparseable address is still shown.
    }
    const room = blocklistName || (da ? "klasseværelset" : "the classroom");
    const focus = params.get("focus");
    if (focus) {
      showFocusHelp(focus, room, site.replace(/^m\./, ""));
      return;
    }
    const allow = blockMode === "allowlist";
    document.querySelector("h1").textContent = da ? "Blokeret i timen" : "Blocked during class";
    if (subtitleEl) {
      subtitleEl.textContent = da
        ? allow
          ? `${site} er ikke en af de hjemmesider, der virker i ${room}.`
          : `${site} er blokeret i ${room}.`
        : allow
          ? `${site} isn't one of the sites that work in ${room}.`
          : `${site} is blocked in ${room}.`;
    }
    document.getElementById("row-url").hidden = true;
    if (endsAt) {
      setText("ends-label", da ? "Klasseværelset slutter" : "Classroom ends");
      const renderLeft = () => {
        const minutes = Math.ceil((endsAt - Date.now()) / 60000);
        const left = da
          ? `${minutes} ${minutes === 1 ? "minut" : "minutter"} tilbage`
          : `${minutes} ${minutes === 1 ? "minute" : "minutes"} left`;
        setText("countdown", formatClock(endsAt));
        setText("ends-at-suffix", minutes > 0 ? " · " + left : "");
      };
      renderLeft();
      setInterval(renderLeft, 15000);
      show("row-ends");
    } else {
      document.querySelector(".details").hidden = true;
    }
    return;
  }

  // The class allows this site with parts of it hidden, which the Focus
  // extension does. This page helps the student get it going; Classroom sends
  // the tab back to the site by itself once Focus answers. `why` is "missing" or
  // "private" (extensions do not run in incognito).
  function showFocusHelp(why, room, address) {
    const site = address === "youtube.com" ? "YouTube" : address;
    const browser = params.get("browser");
    const store =
      {
        edge: "https://microsoftedge.microsoft.com/addons/detail/gmjfgjdhnhcegfelcddbdljdffiaepam",
        firefox: "https://addons.mozilla.org/firefox/addon/digitalhabits-focus/",
        safari: "https://apps.apple.com/app/digital-habits-focus/id1660218371",
      }[browser] ||
      "https://chromewebstore.google.com/detail/redd-focus-hide-distracti/hhblkhfdjijdinijakbmcpkmdfhoadcd";
    // In Safari, Focus is an app that still has to be switched on afterwards.
    const safari = browser === "safari";
    const copy = da
      ? {
          missing: {
            title: `Tilføj Focus for at bruge ${site}`,
            lead: `I ${room} bruger I ${site} uden det, der distraherer. Det klarer Focus for dig.`,
            private: "Ingen kan se, hvad du laver. Heller ikke din lærer.",
            related: "Videoforslag",
            comments: "Kommentarer",
            button: safari ? "Hent Focus i App Store" : "Tilføj Focus",
            steps: [
              "Installer Focus, og åbn den én gang.",
              "Gå til Safari > Indstillinger > Udvidelser, og slå Focus til.",
              "Giv Focus adgang til alle hjemmesider samme sted.",
            ],
            after: `Kom tilbage hertil bagefter. ${site} åbner af sig selv.`,
            ownTitle: "Brug den også i din fritid",
            own: "Med Focus kan du gøre hjemmesider som YouTube og Instagram mindre distraherende ved at skjule det, du ikke vil se.",
            maker: "Focus er lavet af Center for Digitale Vaner og bygger på mere end 10 års forskning på University of Oxford.",
            note: "Har du allerede Focus? Tjek, at den er slået til, opdateret og må bruges på alle hjemmesider.",
          },
          private: {
            title: `Åbn ${site} i et almindeligt vindue`,
            lead: `I ${room} virker ${site} ikke i private vinduer (inkognito). Åbn et almindeligt vindue, og prøv igen der.`,
          },
        }
      : {
          missing: {
            title: `Add Focus to use ${site}`,
            lead: `In ${room} you use ${site} without the distracting parts. Focus hides them for you.`,
            private: "Nobody can see what you do. Not even your teacher.",
            related: "Recommended videos",
            comments: "Comments",
            button: safari ? "Get Focus in the App Store" : "Add Focus",
            steps: [
              "Install Focus and open it once.",
              "Go to Safari > Settings > Extensions and turn Focus on.",
              "In the same place, allow Focus on every website.",
            ],
            after: `Come back here afterwards. ${site} opens by itself.`,
            ownTitle: "Use it in your own time too",
            own: "Focus lets you make websites like YouTube and Instagram less distracting, by hiding the parts you don’t want to see.",
            maker: "It’s built by the Centre for Digital Habits, based on more than 10 years of research at the University of Oxford.",
            note: "Already have Focus? Check that it’s turned on, up to date and allowed on every website.",
          },
          private: {
            title: `Open ${site} in a normal window`,
            lead: `In ${room}, ${site} doesn’t work in private (incognito) windows. Open a normal window and try again there.`,
          },
        };
    const text = copy[why] || copy.missing;
    document.title = text.title;
    document.querySelector("h1").textContent = text.title;
    setText("subtitle", text.lead);
    document.querySelector(".details").hidden = true;
    if (!text.button) return;
    const add = document.getElementById("focus-add");
    add.textContent = text.button;
    add.href = store;
    setText("focus-private", text.private);
    setText("fd-related", text.related);
    setText("fd-comments", text.comments);
    if (safari) {
      const steps = document.getElementById("focus-steps");
      for (const step of text.steps) {
        steps.appendChild(document.createElement("li")).textContent = step;
      }
      show("focus-steps");
    }
    setText("focus-after", text.after);
    setText("focus-own-title", text.ownTitle);
    setText("focus-own", text.own);
    setText("focus-maker", text.maker);
    setText("focus-note", text.note);
    // The page is about Focus, so it carries the logo to look for in the store.
    document.querySelector(".app-icon").src = "./focus-logo.svg";
    show("focus-help");
  }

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
  if (originalUrl) {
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
    setText("source-value", "On schedule");
    show("row-source");
  } else if (source === "manual") {
    setText("source-value", "Manual block");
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

  if (endsAt) {
    show("row-ends");
    if (endsAt >= ALWAYS_ON_CUTOFF_MS) {
      document.getElementById("ends-label").textContent = "Ends";
      countdownEl.textContent = "when turned off";
      endsAtSuffix.textContent = "";
      return;
    }
    const renderCountdown = () => {
      const remainingMs = endsAt - Date.now();
      if (remainingMs <= 0) {
        countdownEl.textContent = "now";
        endsAtSuffix.textContent = "";
        document.getElementById("ends-label").textContent = "Ends";
        return;
      }
      countdownEl.textContent = formatHms(remainingMs);
      endsAtSuffix.textContent = " · at " + formatClock(endsAt);
    };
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
