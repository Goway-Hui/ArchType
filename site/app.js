(function () {
  "use strict";

  // 1. Theme toggle
  const themeBtn = document.getElementById("theme-toggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const cur = document.documentElement.getAttribute("data-theme") === "dark" ? "dark" : "light";
      const next = cur === "dark" ? "light" : "dark";
      document.documentElement.setAttribute("data-theme", next);
      try {
        localStorage.setItem("archtype-theme", next);
      } catch (e) {}
    });
  }

  // 2. Mobile menu toggle
  const menuBtn = document.getElementById("mobile-menu-toggle");
  const mobileNav = document.getElementById("mobile-nav");
  if (menuBtn && mobileNav) {
    menuBtn.addEventListener("click", () => {
      const open = mobileNav.hidden;
      mobileNav.hidden = !open;
      menuBtn.setAttribute("aria-expanded", String(open));
    });
    mobileNav.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => {
        mobileNav.hidden = true;
        menuBtn.setAttribute("aria-expanded", "false");
      });
    });
  }

  // 3. Interactive IME Candidate Bar Demo
  const SCENARIOS = {
    sentence: {
      mode: "中",
      base: "今天下班后",
      preedit: "xiang'qu'zi'jie'shang'ban",
      tag: "整句 + NNLM 重排",
      caption: "长句一次打完，后面紧跟前半截句首词；点击任意候选词体验上屏与分段续打",
      candidates: [
        { text: "想去字节上班", rest: "" },
        { text: "想去字节", rest: "shang'ban", next: [{ text: "上班", rest: "" }, { text: "上半", rest: "" }, { text: "商办", rest: "" }] },
        { text: "想去", rest: "zi'jie'shang'ban", next: [{ text: "字节上班", rest: "" }, { text: "字节", rest: "shang'ban" }] },
        { text: "想", rest: "qu'zi'jie'shang'ban" },
        { text: "象", rest: "qu'zi'jie'shang'ban" },
      ],
    },
    typo: {
      mode: "中",
      base: "欢迎来到",
      preedit: "zhognguo",
      tag: "按键纠错",
      caption: "两键顺序按反（zhognguo）、按成相邻键或多按漏按，照样准确认出目标词",
      candidates: [
        { text: "中国", rest: "" },
        { text: "钟国", rest: "" },
        { text: "中", rest: "guo" },
        { text: "重", rest: "guo" },
      ],
    },
    mixed: {
      mode: "中",
      base: "这个方案",
      preedit: "wanq'ky",
      tag: "全简拼混打",
      caption: "不用全部打全拼，常用词混用声母简拼照样首选命中，少按一半键",
      candidates: [
        { text: "完全可以", rest: "" },
        { text: "完全", rest: "ky" },
        { text: "玩球", rest: "ky" },
        { text: "晚秋", rest: "ky" },
      ],
    },
    english: {
      mode: "中",
      base: "我在用 ",
      preedit: "wechat",
      tag: "中英混打",
      caption: "中英混打无需按 Shift 切换，直接按英文词表规范大小写输出",
      candidates: [
        { text: "WeChat", rest: "" },
        { text: "微信", rest: "" },
        { text: "wechat", rest: "" },
      ],
    },
    emoji: {
      mode: "中",
      base: "",
      preedit: "jin'tian'hao'kai'xin",
      tag: "Emoji 推荐",
      caption: "打到带情绪或具象含义的词时，第 3 个候选顺手带上对应表情",
      candidates: [
        { text: "今天好开心", rest: "" },
        { text: "今天", rest: "hao'kai'xin" },
        { text: "今天好开心😊", rest: "" },
        { text: "今天好", rest: "kai'xin" },
      ],
    },
    calc: {
      mode: "v",
      base: "报销合计：",
      preedit: "v12345.67",
      tag: "计算器 / 大写金额",
      caption: "v 开头直接算四则运算（v1+2*3 → 7）或一键转财务中文大写金额",
      candidates: [
        { text: "壹万贰仟叁佰肆拾伍元陆角柒分", rest: "" },
        { text: "一万二千三百四十五点六七", rest: "" },
        { text: "12345.67", rest: "" },
      ],
    },
  };

  const committedEl = document.getElementById("demo-committed");
  const inlinePreeditEl = document.getElementById("demo-preedit-inline");
  const panelPreeditEl = document.getElementById("ime-preedit");
  const tagEl = document.getElementById("ime-tag");
  const captionEl = document.getElementById("demo-caption");
  const modePillEl = document.getElementById("demo-mode-pill");
  const candContainer = document.getElementById("ime-candidates");

  let currentScenarioKey = "sentence";

  function renderCandidates(list, baseText, scenario) {
    if (!candContainer) return;
    candContainer.innerHTML = "";
    list.forEach((item, index) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "ime-cand" + (index === 0 ? " is-primary" : "");
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", String(index === 0));
      btn.innerHTML = `<span class="ime-cand-idx">${index + 1}</span><span>${escapeHtml(item.text)}</span>`;
      btn.addEventListener("click", () => {
        const nextCommitted = baseText + item.text;
        if (committedEl) committedEl.textContent = nextCommitted;
        if (item.rest) {
          if (inlinePreeditEl) inlinePreeditEl.textContent = item.rest;
          if (panelPreeditEl) panelPreeditEl.textContent = item.rest;
          const nextList = item.next || [{ text: "（继续选择剩余拼音）", rest: "" }];
          renderCandidates(nextList, nextCommitted, scenario);
        } else {
          if (inlinePreeditEl) inlinePreeditEl.textContent = "";
          if (panelPreeditEl) panelPreeditEl.textContent = "已上屏 · 点击下方场景可再次体验";
          candContainer.innerHTML = `<button type="button" class="ime-cand is-primary" id="demo-replay">↻ 重播此场景</button>`;
          const replayBtn = document.getElementById("demo-replay");
          if (replayBtn) {
            replayBtn.addEventListener("click", () => loadScenario(currentScenarioKey));
          }
        }
      });
      candContainer.appendChild(btn);
    });
  }

  function loadScenario(key) {
    const scenario = SCENARIOS[key];
    if (!scenario) return;
    currentScenarioKey = key;
    if (modePillEl) modePillEl.textContent = scenario.mode;
    if (committedEl) committedEl.textContent = scenario.base;
    if (inlinePreeditEl) inlinePreeditEl.textContent = scenario.preedit;
    if (panelPreeditEl) panelPreeditEl.textContent = scenario.preedit;
    if (tagEl) tagEl.textContent = scenario.tag;
    if (captionEl) captionEl.textContent = scenario.caption;
    renderCandidates(scenario.candidates, scenario.base, scenario);

    document.querySelectorAll(".scenario-chip").forEach((chip) => {
      chip.classList.toggle("is-active", chip.getAttribute("data-scenario") === key);
    });
  }

  document.querySelectorAll(".scenario-chip").forEach((chip) => {
    chip.addEventListener("click", () => {
      loadScenario(chip.getAttribute("data-scenario"));
    });
  });

  loadScenario("sentence");

  // 4. Screenshot Gallery Tabs + Lightbox
  document.querySelectorAll("[data-gallery-tab]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = btn.getAttribute("data-gallery-tab");
      document.querySelectorAll("[data-gallery-tab]").forEach((b) => {
        const active = b === btn;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-selected", String(active));
      });
      document.querySelectorAll("[data-gallery-panel]").forEach((p) => {
        p.classList.toggle("is-active", p.getAttribute("data-gallery-panel") === target);
      });
    });
  });

  const lightbox = document.getElementById("lightbox");
  const lightboxImg = document.getElementById("lightbox-img");
  const lightboxCap = document.getElementById("lightbox-caption");
  const lightboxClose = document.getElementById("lightbox-close");

  function closeLightbox() {
    if (lightbox) lightbox.hidden = true;
    document.body.style.overflow = "";
  }

  document.querySelectorAll(".shot-card").forEach((card) => {
    card.setAttribute("tabindex", "0");
    card.setAttribute("role", "button");
    const openCard = () => {
      const img = card.querySelector("img");
      const cap = card.querySelector("figcaption strong");
      if (!img || !lightbox || !lightboxImg) return;
      lightboxImg.src = img.src;
      lightboxImg.alt = img.alt;
      if (lightboxCap) lightboxCap.textContent = cap ? cap.textContent : img.alt;
      lightbox.hidden = false;
      document.body.style.overflow = "hidden";
    };
    card.addEventListener("click", openCard);
    card.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        openCard();
      }
    });
  });

  if (lightboxClose) lightboxClose.addEventListener("click", closeLightbox);
  if (lightbox) {
    lightbox.addEventListener("click", (e) => {
      if (e.target === lightbox) closeLightbox();
    });
  }
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && lightbox && !lightbox.hidden) closeLightbox();
  });

  // 5. OS Tabs + Auto-detection
  function selectOsTab(os) {
    document.querySelectorAll("[data-os-tab]").forEach((btn) => {
      const active = btn.getAttribute("data-os-tab") === os;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", String(active));
    });
    document.querySelectorAll("[data-os-panel]").forEach((panel) => {
      panel.classList.toggle("is-active", panel.getAttribute("data-os-panel") === os);
    });
  }

  document.querySelectorAll("[data-os-tab]").forEach((btn) => {
    btn.addEventListener("click", () => selectOsTab(btn.getAttribute("data-os-tab")));
  });

  const ua = (navigator.userAgent || "").toLowerCase();
  const heroInstallLabel = document.getElementById("hero-install-label");
  if (ua.includes("mac os") || ua.includes("macintosh")) {
    selectOsTab("macos");
    if (heroInstallLabel) heroInstallLabel.textContent = "安装 macOS 版 ArchType";
  } else if (ua.includes("windows")) {
    selectOsTab("windows");
    if (heroInstallLabel) heroInstallLabel.textContent = "安装 Windows 版 ArchType";
  } else {
    selectOsTab("linux");
    if (heroInstallLabel) heroInstallLabel.textContent = "安装 Linux 版 ArchType";
  }

  // 6. Copy buttons + Toast
  let toastTimer = null;
  const toastEl = document.getElementById("toast");

  function showToast(msg) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toastEl.hidden = true;
    }, 2000);
  }

  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const target = document.getElementById(btn.getAttribute("data-copy-target"));
      if (!target) return;
      const text = target.textContent || "";
      try {
        await navigator.clipboard.writeText(text);
        showToast("已复制到剪贴板");
      } catch (e) {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        document.execCommand("copy");
        document.body.removeChild(ta);
        showToast("已复制到剪贴板");
      }
    });
  });

  // 7. Progressive GitHub Releases Hydration (never blocks or fails visually)
  fetch("https://api.github.com/repos/Goway-Hui/ArchType/releases/latest", {
    headers: { Accept: "application/vnd.github+json" },
  })
    .then((res) => (res.ok ? res.json() : null))
    .then((data) => {
      if (!data || !data.tag_name) return;
      const tag = data.tag_name;
      const badge = document.getElementById("release-version-badge");
      if (badge) badge.textContent = "最新版本 " + tag;
      document.querySelectorAll(".js-ver").forEach((el) => {
        el.textContent = tag;
      });
      if (Array.isArray(data.assets)) {
        const macPkg = data.assets.find((a) => a.name && a.name.endsWith("-macos.pkg"));
        const winMsi = data.assets.find((a) => a.name && a.name.endsWith(".msi"));
        const macBtn = document.getElementById("dl-macos-pkg");
        const winBtn = document.getElementById("dl-win-msi");
        if (macPkg && macBtn) macBtn.href = macPkg.browser_download_url;
        if (winMsi && winBtn) winBtn.href = winMsi.browser_download_url;
      }
    })
    .catch(() => {});

  function escapeHtml(str) {
    return str
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }
})();
