(() => {
  document.documentElement.setAttribute("data-js", "true");
  const LANGUAGE_REDIRECT_KEY = "oasis7_pages_lang_redirect_done_v1";
  const LANGUAGE_MANUAL_CHOICE_KEY = "oasis7_pages_lang_manual_choice_v1";
  const releaseRefreshCallbacks = [];
  // A historical download section is bound to its recorded tag, never to latest.
  const historicalReleaseTag = document.querySelector("[data-historical-release-tag]")
    ?.getAttribute("data-historical-release-tag") || "";

  let releaseCandidate = null;
  const releaseAssetUrl = (fallbackUrl) => window.oasis7Release.assetUrl(releaseCandidate, fallbackUrl);
  const setDownloadLink = (node, url) => {
    if (!node) return;
    if (url) {
      node.setAttribute("href", url);
      node.removeAttribute("aria-disabled");
    } else {
      node.removeAttribute("href");
      node.setAttribute("aria-disabled", "true");
    }
  };

  const safeGetStorage = (key) => {
    try {
      return window.localStorage.getItem(key);
    } catch {
      return null;
    }
  };

  const safeSetStorage = (key, value) => {
    try {
      window.localStorage.setItem(key, value);
    } catch {
      return;
    }
  };

  const resolvePreferredLanguage = () => {
    const browserLanguages = Array.isArray(window.navigator.languages)
      ? window.navigator.languages
      : [];
    const firstLanguage = browserLanguages.find(
      (lang) => typeof lang === "string" && lang.trim().length > 0,
    );
    return String(firstLanguage || window.navigator.language || "").toLowerCase();
  };

  const isDocsPath = (pathname) => /\/doc\/(?:cn|en)\//.test(pathname);

  const maybeRedirectByLanguageOnFirstVisit = () => {
    const manualChoice = safeGetStorage(LANGUAGE_MANUAL_CHOICE_KEY);
    if (manualChoice === "zh" || manualChoice === "en") {
      return;
    }

    if (safeGetStorage(LANGUAGE_REDIRECT_KEY) === "1") {
      return;
    }

    const targetAttribute = resolvePreferredLanguage().startsWith("en") ? "data-locale-en" : "data-locale-zh";
    const declared = document.documentElement.getAttribute(targetAttribute);
    if (!declared || isDocsPath(window.location.pathname)) return;
    const target = new URL(declared, window.location.href);
    if (target.origin !== window.location.origin) return;
    safeSetStorage(LANGUAGE_REDIRECT_KEY, "1");
    if (target.pathname === window.location.pathname) return;
    target.search = window.location.search;
    target.hash = window.location.hash;
    window.location.replace(target.href);
  };

  const bindLanguageChoicePersistence = () => {
    document.querySelectorAll("[data-lang-choice]").forEach((link) => {
      const baseHref = String(link.getAttribute("href") || "");
      link.addEventListener("click", () => {
        const choice = link.getAttribute("data-lang-choice");
        if (choice === "zh" || choice === "en") {
          safeSetStorage(LANGUAGE_MANUAL_CHOICE_KEY, choice);
          safeSetStorage(LANGUAGE_REDIRECT_KEY, "1");
        }
        const currentHash = String(window.location.hash || "");
        if (baseHref && !baseHref.includes("#")) {
          link.setAttribute("href", currentHash && currentHash !== "#" ? `${baseHref}${currentHash}` : baseHref);
        }
      });
    });
  };

  const bindSectionReveal = () => {
    const revealNodes = Array.from(document.querySelectorAll("[data-reveal]"));
    if (!revealNodes.length) {
      return;
    }

    const revealAll = () => {
      revealNodes.forEach((node) => node.classList.add("revealed"));
    };

    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      revealAll();
      return;
    }

    const observer = new IntersectionObserver(
      (entries, obs) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) {
            return;
          }
          entry.target.classList.add("revealed");
          obs.unobserve(entry.target);
        });
      },
      {
        threshold: 0.18,
      },
    );

    revealNodes.forEach((node) => observer.observe(node));

    window.setTimeout(() => {
      revealAll();
      observer.disconnect();
    }, 1800);
  };

  const bindActiveNav = () => {
    const nav = document.querySelector("[data-section-nav]");
    if (!nav) {
      return;
    }

    const links = Array.from(nav.querySelectorAll("a[href^='#']"));
    if (!links.length) {
      return;
    }

    const linkMap = new Map();
    const sections = [];

    links.forEach((link) => {
      const id = link.getAttribute("href")?.slice(1);
      if (!id) {
        return;
      }
      const section = document.getElementById(id);
      if (!section) {
        return;
      }
      linkMap.set(section, link);
      sections.push(section);
    });

    const setActiveLink = (link) => {
      links.forEach((node) => {
        if (node === link) {
          node.classList.add("active");
          node.setAttribute("aria-current", "location");
        } else {
          node.classList.remove("active");
          node.removeAttribute("aria-current");
        }
      });
    };

    const syncFromHash = () => {
      const currentHash = String(window.location.hash || "");
      const matched = currentHash ? links.find((item) => item.getAttribute("href") === currentHash) : null;
      if (matched) {
        setActiveLink(matched);
        return true;
      }
      return false;
    };

    if (!syncFromHash() && links[0]) {
      setActiveLink(links[0]);
    }
    links.forEach((link) => link.addEventListener("click", () => setActiveLink(link)));
    window.addEventListener("hashchange", syncFromHash);

    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries
          .filter((entry) => entry.isIntersecting)
          .sort((first, second) => second.intersectionRatio - first.intersectionRatio);
        if (!visible.length) {
          return;
        }
        const current = visible[0].target;
        const link = linkMap.get(current);
        if (link) {
          setActiveLink(link);
        }
      },
      {
        rootMargin: "-28% 0px -54% 0px",
        threshold: [0.2, 0.35, 0.5],
      },
    );

    sections.forEach((section) => observer.observe(section));
  };

  const fallbackCopyText = (text) => {
    if (!document.body || typeof document.body.appendChild !== "function" || typeof document.execCommand !== "function") {
      return false;
    }
    const helper = document.createElement("textarea");
    helper.value = text;
    helper.setAttribute("readonly", "true");
    if (helper.style) {
      helper.style.position = "fixed";
      helper.style.opacity = "0";
      helper.style.pointerEvents = "none";
    }
    document.body.appendChild(helper);
    let ok = false;
    try {
      if (typeof helper.select === "function") helper.select();
      ok = Boolean(document.execCommand("copy"));
    } catch {
      ok = false;
    }
    if (typeof helper.remove === "function") helper.remove();
    else if (helper.parentNode && typeof helper.parentNode.removeChild === "function") helper.parentNode.removeChild(helper);
    return ok;
  };

  const resolveCodeContextHeading = (node) => {
    let cur = node;
    while (cur && cur.parentNode) {
      const siblings = Array.from(cur.parentNode.children || []);
      const idx = siblings.indexOf(cur);
      for (let i = idx - 1; i >= 0; i -= 1) {
        const tag = String(siblings[i]?.tagName || "").toUpperCase();
        if (tag === "H2" || tag === "H3" || tag === "SUMMARY") {
          return String(siblings[i].textContent || "").trim();
        }
      }
      if (String(cur.parentNode.tagName || "").toUpperCase() === "MAIN") break;
      cur = cur.parentNode;
    }
    return "";
  };

  const bindDocCodeBlocks = () => {
    if (typeof document.createElement !== "function") return;
    const isZh = String(document.documentElement.lang || "").toLowerCase().startsWith("zh");
    const copyLabel = isZh ? "复制代码" : "Copy code";
    const copiedLabel = isZh ? "已复制" : "Copied";
    const failedLabel = isZh ? "复制失败，请手动复制" : "Copy failed, select manually";
    const copiedLiveLabel = isZh ? "代码已复制到剪贴板" : "Code copied to clipboard";
    let blockSeq = 0;
    document.querySelectorAll(".docs-main pre").forEach((pre) => {
      if (typeof pre.closest === "function" && pre.closest(".story-reader")) return;
      blockSeq += 1;
      const heading = resolveCodeContextHeading(pre);
      const blockLabel = isZh
        ? (heading ? `代码片段 ${blockSeq}：${heading}` : `代码片段 ${blockSeq}`)
        : (heading ? `Code block ${blockSeq}: ${heading}` : `Code block ${blockSeq}`);
      const buttonIdleAria = isZh ? `复制${blockLabel}` : `Copy ${blockLabel}`;
      if (!pre.hasAttribute("tabindex")) pre.setAttribute("tabindex", "0");
      if (!pre.hasAttribute("role")) pre.setAttribute("role", "region");
      if (!pre.hasAttribute("aria-label")) pre.setAttribute("aria-label", blockLabel);
      if (
        pre.getAttribute("data-code-enhanced") === "true"
        || !pre.parentNode
        || typeof pre.parentNode.insertBefore !== "function"
      ) {
        return;
      }
      pre.setAttribute("data-code-enhanced", "true");
      const toolbar = document.createElement("div");
      toolbar.className = "doc-code-toolbar";
      const liveNode = document.createElement("span");
      liveNode.className = "sr-only";
      liveNode.setAttribute("data-doc-code-live", "true");
      liveNode.setAttribute("aria-live", "polite");
      liveNode.setAttribute("aria-atomic", "true");
      const button = document.createElement("button");
      button.type = "button";
      button.className = "doc-code-copy";
      button.setAttribute("data-doc-code-copy", "true");
      button.setAttribute("aria-label", buttonIdleAria);
      button.textContent = copyLabel;
      let resetTimer = 0;
      const markResult = (ok) => {
        if (resetTimer) window.clearTimeout(resetTimer);
        if (ok) {
          button.textContent = copiedLabel;
          button.setAttribute("aria-label", `${copiedLabel} (${blockLabel})`);
          button.removeAttribute("data-copy-error");
          button.setAttribute("data-copied", "true");
          liveNode.textContent = copiedLiveLabel;
        } else {
          button.textContent = failedLabel;
          button.setAttribute("aria-label", `${failedLabel} (${blockLabel})`);
          button.removeAttribute("data-copied");
          button.setAttribute("data-copy-error", "true");
          liveNode.textContent = failedLabel;
        }
        resetTimer = window.setTimeout(() => {
          resetTimer = 0; button.textContent = copyLabel;
          button.setAttribute("aria-label", buttonIdleAria);
          button.removeAttribute("data-copied");
          button.removeAttribute("data-copy-error");
          liveNode.textContent = "";
        }, ok ? 1800 : 2400);
      };
      button.addEventListener("click", () => {
        const codeNode = typeof pre.querySelector === "function" ? pre.querySelector("code") : null;
        const text = String((codeNode || pre).textContent || "");
        const write =
          window.navigator && window.navigator.clipboard && typeof window.navigator.clipboard.writeText === "function"
            ? window.navigator.clipboard.writeText(text)
            : Promise.reject(new Error("clipboard_unavailable"));
        Promise.resolve(write)
          .then(() => markResult(true))
          .catch(() => markResult(fallbackCopyText(text)));
      });
      toolbar.appendChild(button);
      toolbar.appendChild(liveNode);
      pre.parentNode.insertBefore(toolbar, pre);
    });
  };

  const bindLatestReleaseMeta = () => {
    const tagNodes = Array.from(document.querySelectorAll("[data-release-tag]"));
    const dateNodes = Array.from(document.querySelectorAll("[data-release-date]"));
    const notesLinks = Array.from(document.querySelectorAll("[data-release-notes-link]"));
    if (!tagNodes.length && !dateNodes.length && !notesLinks.length) {
      return;
    }
    if (typeof window.fetch !== "function") {
      return;
    }

    const apiUrl = window.oasis7Release.releaseApi(historicalReleaseTag);
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    let timeoutId = 0;
    if (controller) {
      timeoutId = window.setTimeout(() => {
        controller.abort();
      }, 4500);
    }

    const requestOptions = {
      headers: {
        Accept: "application/vnd.github+json",
      },
    };
    if (controller) {
      requestOptions.signal = controller.signal;
    }

    const statusNodes = Array.from(document.querySelectorAll("[data-release-status]"));
    const pageLang = String(document.documentElement.lang || "").toLowerCase();
    const isZhRelease = pageLang.startsWith("zh");
    statusNodes.forEach((node) => {
      node.setAttribute("data-release-state", "checking");
      node.textContent = historicalReleaseTag
        ? (isZhRelease ? "正在核对历史版本发行元数据…" : "Checking historical release metadata…")
        : (isZhRelease ? "正在核对发行元数据…" : "Checking release metadata…");
    });

    window
      .fetch(apiUrl, requestOptions)
      .then((response) => {
        if (!response.ok) {
          throw new Error(`release lookup failed: ${response.status}`);
        }
        return response.json();
      })
      .then((release) => {
        const candidate = window.oasis7Release.fromRelease(release, historicalReleaseTag);
        const tagName = candidate.tag;
        const publishedAt = candidate.publishedAt;
        releaseCandidate = candidate;
        tagNodes.forEach((node) => {
          node.textContent = tagName;
        });

        const releaseUrl = candidate.notes;
        notesLinks.forEach((node) => {
          node.setAttribute("href", releaseUrl);
        });

        const locale = isZhRelease ? "zh-CN" : "en-US";
        const formattedDate = new Intl.DateTimeFormat(locale, { year: "numeric", month: "short", day: "2-digit" }).format(new Date(publishedAt));
        const dateSep = isZhRelease ? "：" : ": ";

        dateNodes.forEach((node) => {
          const prefix = String(node.getAttribute("data-release-date-prefix") || "").trim();
          node.textContent = prefix ? `${prefix}${dateSep}${formattedDate}` : formattedDate;
        });
        document.querySelectorAll('a[href*="oasis7-checksums.txt"]').forEach((node) => {
          setDownloadLink(node, releaseAssetUrl(node.getAttribute("href")));
        });
        statusNodes.forEach((node) => {
          node.setAttribute("data-release-state", "loaded");
          node.textContent = historicalReleaseTag
            ? (isZhRelease ? "已读取历史版本发行元数据；未代签安装或玩法验收。" : "Historical release metadata loaded; not installation or gameplay validation.")
            : (isZhRelease ? "已读取发行元数据；未代签安装或玩法验收。" : "Release metadata loaded; not installation or gameplay validation.");
        });
        releaseRefreshCallbacks.forEach((refresh) => refresh());
      })
      .catch(() => {
        statusNodes.forEach((node) => {
          node.setAttribute("data-release-state", "fallback");
          node.textContent = historicalReleaseTag
            ? (isZhRelease ? "在线核对暂不可用；当前保留已记录的静态历史版本元数据。" : "Live metadata check unavailable; retaining recorded static historical release metadata.")
            : (isZhRelease ? "在线核对暂不可用；当前保留静态版本记录。" : "Live metadata check unavailable; retaining static release metadata.");
        });
      })
      .finally(() => {
        if (timeoutId) {
          window.clearTimeout(timeoutId);
        }
      });
  };

  const bindReleaseDownloadSurface = () => {
    const surfaces = Array.from(document.querySelectorAll("[data-download-surface]"));
    if (!surfaces.length) {
      return;
    }

    const pageLang = String(document.documentElement.lang || "").toLowerCase();
    const isZh = pageLang.startsWith("zh");
    const platformLabels = {
      windows: "Windows x64",
      macos: "macOS x64",
      linux: "Linux x64",
    };
    const buildRecommendationText = (platformId, mode) => {
      const platformLabel = platformLabels[platformId] || platformId;
      if (isZh) {
        if (mode === "auto") {
          return {
            badge: "当前设备推荐",
            footnote: `已按当前设备优先选中 ${platformLabel}；如果你要给其他机器下载，可切换上方平台按钮。`,
          };
        }
        if (mode === "manual") {
          return {
            badge: "手动切换平台",
            footnote: `当前显示的是你手动切换后的 ${platformLabel} 主包；如果要恢复自动判断，请刷新页面后按当前设备重新选择。`,
          };
        }
        return {
          badge: "按平台选择主包",
          footnote: `当前无法可靠识别设备平台，默认展示 ${platformLabel} 主包；如果你要给其他机器下载，可切换上方平台按钮。`,
        };
      }

      if (mode === "auto") {
        return {
          badge: "Recommended for this device",
          footnote: `The page auto-selected ${platformLabel} for the current device. Switch platforms above if you are downloading for a different machine.`,
        };
      }
      if (mode === "manual") {
        return {
          badge: "Manually selected platform",
          footnote: `You manually switched to the ${platformLabel} primary package. Refresh the page if you want the surface to follow device detection again.`,
        };
      }
      return {
        badge: "Choose a platform",
        footnote: `The page could not confidently detect the current device platform, so it is showing the ${platformLabel} primary package by default. Switch platforms above if needed.`,
      };
    };

    const detectPreferredPlatform = () => {
      const uaData = window.navigator && window.navigator.userAgentData ? window.navigator.userAgentData : null;
      const userAgent = window.navigator ? String(window.navigator.userAgent || "").toLowerCase() : "";
      const platform = window.navigator ? String(window.navigator.platform || "").toLowerCase() : "";
      const uaPlatform = uaData ? String(uaData.platform || "").toLowerCase() : "";
      const candidateText = [uaPlatform, platform, userAgent]
        .filter(Boolean)
        .join(" ");
      const isMobile =
        (uaData && uaData.mobile === true) ||
        /android|iphone|ipad|ipod|mobile/.test(candidateText);
      // The advertised packages are x64. An explicitly ARM device must not
      // inherit an automatic x64 recommendation from its operating-system name.
      if (isMobile || /\barm(?:64)?\b|aarch64/.test(candidateText)) {
        return "";
      }

      const candidates = [
        uaPlatform,
        platform,
        userAgent,
      ]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();

      if (candidates.includes("mac") || candidates.includes("darwin")) {
        return "macos";
      }
      if (/\bwindows\b|\bwin32\b|\bwin64\b|\bwinnt\b/.test(candidates)) {
        return "windows";
      }
      if (candidates.includes("linux") || candidates.includes("x11")) {
        return "linux";
      }
      return "";
    };

    surfaces.forEach((surface) => {
      const buttons = Array.from(surface.querySelectorAll("[data-download-platform-button]"));
      const sourceNodes = Array.from(surface.querySelectorAll("[data-download-platform-source]"));
      if (!buttons.length || !sourceNodes.length) {
        return;
      }

      const sourceMap = new Map();
      sourceNodes.forEach((node) => {
        const platformId = String(node.getAttribute("data-download-platform-source") || "").trim();
        if (!platformId) {
          return;
        }

        const readText = (selector) => {
          const target = node.querySelector(selector);
          return target ? target.textContent.trim() : "";
        };

        sourceMap.set(platformId, {
          url: String(node.getAttribute("data-download-source-url") || "").trim(),
          title: readText("[data-download-source-title]"),
          badge: readText("[data-download-source-badge]"),
          footnote: readText("[data-download-source-footnote]"),
          copy: readText("[data-download-source-copy]"),
          linkLabel: readText("[data-download-source-link-label]"),
          requirements: readText("[data-download-source-requirements]"),
          install: readText("[data-download-source-install]"),
          trust: readText("[data-download-source-trust]"),
          support: readText("[data-download-source-support]"),
        });
      });

      const badgeNode = surface.querySelector("[data-download-primary-badge]");
      const titleNode = surface.querySelector("[data-download-primary-title]");
      const copyNode = surface.querySelector("[data-download-primary-copy]");
      const linkNode = surface.querySelector("[data-download-primary-link]");
      const requirementsNode = surface.querySelector("[data-download-primary-requirements]");
      const installNode = surface.querySelector("[data-download-primary-install]");
      const trustNode = surface.querySelector("[data-download-primary-trust]");
      const supportNode = surface.querySelector("[data-download-primary-support]");
      const footnoteNode = surface.querySelector("[data-download-primary-footnote]");

      const applyPlatform = (platformId, selectionMode) => {
        const next = sourceMap.get(platformId);
        if (!next) {
          surface.setAttribute("data-download-active-platform", "");
          setDownloadLink(linkNode, "");
          if (titleNode) titleNode.textContent = isZh ? "请选择下载目标平台" : "Choose the target platform";
          if (badgeNode) badgeNode.textContent = isZh ? "未知或不支持的当前设备" : "Unknown or unsupported device";
          if (copyNode) copyNode.textContent = isZh ? "不推荐本设备安装。可为其他受支持的桌面设备手动选择；也可以继续阅读。" : "No package is recommended for this device. You may manually choose a supported desktop target or keep reading.";
          if (footnoteNode) footnoteNode.textContent = isZh ? "请选择目标平台；这里未确认本设备兼容性。" : "Choose a target platform; this device's compatibility is not confirmed.";
          [requirementsNode, installNode, trustNode, supportNode].forEach((node) => { if (node) node.textContent = isZh ? "请先选择目标平台并核对对应发行说明。" : "Choose a target platform and check its release notes first."; });
          buttons.forEach((button) => { button.setAttribute("aria-pressed", "false"); button.classList.remove("is-active"); });
          return;
        }

        surface.setAttribute("data-download-active-platform", platformId);
        surface.setAttribute("data-download-selection-mode", selectionMode);
        buttons.forEach((button) => {
          const isActive = String(button.getAttribute("data-download-platform-button") || "") === platformId;
          button.classList.toggle("is-active", isActive);
          button.setAttribute("aria-pressed", isActive ? "true" : "false");
        });

        const recommendationText = buildRecommendationText(platformId, selectionMode);
        if (badgeNode) {
          badgeNode.textContent = historicalReleaseTag ? next.badge : recommendationText.badge;
        }
        if (titleNode && next.title) {
          titleNode.textContent = next.title;
        }
        if (copyNode && next.copy) {
          copyNode.textContent = next.copy;
        }
        if (linkNode && next.url) {
          setDownloadLink(linkNode, releaseAssetUrl(next.url));
        }
        if (linkNode && next.linkLabel) {
          linkNode.textContent = next.linkLabel;
        }
        if (requirementsNode && next.requirements) {
          requirementsNode.textContent = next.requirements;
        }
        if (installNode && next.install) {
          installNode.textContent = next.install;
        }
        if (trustNode && next.trust) {
          trustNode.textContent = next.trust;
        }
        if (supportNode && next.support) {
          supportNode.textContent = next.support;
        }
        if (footnoteNode) {
          footnoteNode.textContent = releaseCandidate && !releaseAssetUrl(next.url)
            ? (historicalReleaseTag
              ? (isZh ? "该历史版本缺少此平台资产或 checksum，下载链接已停用；请核对发行说明。" : "This historical release lacks the platform asset or checksum. Download link disabled; check its release notes.")
              : (isZh ? "本候选缺少此平台资产或 checksum，下载推荐已停止。请查看发行说明或换平台。" : "This candidate lacks the platform asset or checksum. Download recommendation stopped; see release notes or choose another platform."))
            : (historicalReleaseTag ? next.footnote : recommendationText.footnote);
        }
      };

      buttons.forEach((button) => {
        button.addEventListener("click", () => {
          applyPlatform(String(button.getAttribute("data-download-platform-button") || ""), "manual");
        });
      });

      const detected = detectPreferredPlatform();
      const initialPlatform = sourceMap.has(detected) ? detected : "";
      const initialMode = detected && sourceMap.has(detected) ? "auto" : "neutral";
      releaseRefreshCallbacks.push(() => {
        const active = surface.getAttribute("data-download-active-platform");
        const mode = surface.getAttribute("data-download-selection-mode") || initialMode;
        applyPlatform(active, mode);
      });
      applyPlatform(initialPlatform, initialMode);
    });
  };

  maybeRedirectByLanguageOnFirstVisit();
  bindLanguageChoicePersistence();
  bindReleaseDownloadSurface();

  const menu = document.querySelector("[data-menu]");
  const toggle = document.querySelector("[data-menu-toggle]");
  const langToggle = document.querySelector("[data-lang-toggle]");
  const langPopover = document.querySelector("[data-lang-popover]");
  const langItems = Array.from(document.querySelectorAll("[data-lang-item]"));
  const yearNode = document.querySelector("[data-year]");

  if (yearNode) {
    yearNode.textContent = String(new Date().getFullYear());
  }

  const setMenuOpen = (open) => {
    if (!menu || !toggle) return;
    menu.setAttribute("data-open", open ? "true" : "false");
    toggle.setAttribute("aria-expanded", open ? "true" : "false");
  };
  const setLangOpen = (open) => {
    if (!langPopover || !langToggle) return;
    langPopover.setAttribute("data-open", open ? "true" : "false");
    langToggle.setAttribute("aria-expanded", open ? "true" : "false");
  };

  if (menu && toggle) {
    if (!menu.id) menu.id = "site-nav-menu";
    if (!toggle.hasAttribute("aria-controls")) toggle.setAttribute("aria-controls", menu.id);
    setMenuOpen(menu.getAttribute("data-open") === "true");
    toggle.addEventListener("click", () => {
      const nextOpen = menu.getAttribute("data-open") !== "true";
      if (nextOpen) setLangOpen(false);
      setMenuOpen(nextOpen);
    });
    menu.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => setMenuOpen(false));
    });
    const onMenuFocusOut = (e) => { const n = e && e.relatedTarget; if (n instanceof Node && menu.getAttribute("data-open") === "true" && !menu.contains(n) && !toggle.contains(n)) setMenuOpen(false); };
    menu.addEventListener("focusout", onMenuFocusOut); toggle.addEventListener("focusout", onMenuFocusOut);
    document.addEventListener("click", (event) => {
      const target = event.target;
      if (target instanceof Node && menu.getAttribute("data-open") === "true" && !menu.contains(target) && !toggle.contains(target)) {
        setMenuOpen(false);
      }
    });
  }

  if (langToggle && langPopover) {
    const openPopover = () => {
      setMenuOpen(false);
      setLangOpen(true);
    };
    langToggle.addEventListener("click", () => {
      if (langPopover.getAttribute("data-open") === "true") setLangOpen(false);
      else openPopover();
    });
    langToggle.addEventListener("keydown", (event) => {
      if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        openPopover();
        if (langItems[0]) langItems[0].focus();
      }
    });
    langItems.forEach((item, index) => {
      item.addEventListener("keydown", (event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          setLangOpen(false);
          if (typeof langToggle.focus === "function") langToggle.focus();
          return;
        }
        if (event.key === "ArrowDown") {
          event.preventDefault();
          (langItems[index + 1] || langItems[0]).focus();
        } else if (event.key === "ArrowUp") {
          event.preventDefault();
          (langItems[index - 1] || langItems[langItems.length - 1]).focus();
        }
      });
    });
    document.addEventListener("click", (event) => {
      const target = event.target;
      if (target instanceof Node && !langToggle.contains(target) && !langPopover.contains(target)) {
        setLangOpen(false);
      }
    });
    const onLangFocusOut = (e) => { const n = e && e.relatedTarget; if (n instanceof Node && langPopover.getAttribute("data-open") === "true" && !langPopover.contains(n) && !langToggle.contains(n)) setLangOpen(false); };
    langPopover.addEventListener("focusout", onLangFocusOut); langToggle.addEventListener("focusout", onLangFocusOut);
    langPopover.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => setLangOpen(false));
    });
  }

  if ((menu && toggle) || (langToggle && langPopover)) {
    document.addEventListener("keydown", (event) => {
      if (!event || event.defaultPrevented || event.key !== "Escape") return;
      if (langPopover && langPopover.getAttribute("data-open") === "true") {
        setLangOpen(false);
        if (langToggle && typeof langToggle.focus === "function") langToggle.focus();
      } else if (menu && menu.getAttribute("data-open") === "true") {
        setMenuOpen(false);
        if (toggle && typeof toggle.focus === "function") toggle.focus();
      }
    });
  }

  for (const [anchor, selector] of [["#download", "[data-preview-details]"], ["#package-download", "[data-preview-details]"], ["#world-laws", "#world-laws > details"], ["#lore", "#lore > details"], ["#contribute", "#contribute > details"], ["#case-conditions", "#case-conditions"]]) {
    const previewDetails = document.querySelector(selector);
    if (!previewDetails) continue;
    const target = document.querySelector(anchor);
    let previewLinkHashPending = false;
    const positionTarget = (focus = false, forceScroll = true) => {
      requestAnimationFrame(() => {
        if (window.location.hash !== anchor || !previewDetails.open || !target) return;
        const rect = target.getBoundingClientRect();
        if (forceScroll || rect.top < 0 || rect.top >= window.innerHeight / 2) {
          target.scrollIntoView({ block: "start", behavior: "instant" });
        }
        if (focus) {
          const destination = target.querySelector("h2, h3, summary") || target;
          if (!destination.matches("button, summary")) destination.setAttribute("tabindex", "-1");
          destination.focus({ preventScroll: true });
        }
      });
    };
    const openPreviewFromHash = () => {
      if (window.location.hash !== anchor) { previewLinkHashPending = false; return; }
      // The link already opened it before native navigation; a later hash event must not undo a quick close.
      if (previewLinkHashPending) { previewLinkHashPending = false; return; }
      const wasOpen = previewDetails.open;
      previewDetails.open = true;
      positionTarget(false, !wasOpen);
    };
    openPreviewFromHash();
    window.addEventListener("hashchange", openPreviewFromHash);
    document.querySelectorAll(`a[href="${anchor}"]`).forEach((link) => {
      link.addEventListener("click", (event) => {
        if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        if (window.location.hash !== anchor) previewLinkHashPending = true;
        previewDetails.open = true;
        positionTarget(event.detail === 0, true);
      });
    });
  }

  bindSectionReveal();
  bindActiveNav();
  bindDocCodeBlocks();
  // Evidence is tied to one recorded release, never inferred from a newer tag or its assets.
  document.querySelectorAll("[data-package-validation-copy]").forEach((node) => {
    const recordedCopy = node.textContent;
    const refresh = () => {
      const tag = node.closest(".preview-validation")?.querySelector("[data-package-candidate-tag]");
      if (tag) tag.textContent = releaseCandidate ? releaseCandidate.tag : node.dataset.verifiedRelease;
      if (!releaseCandidate || releaseCandidate.tag === node.dataset.verifiedRelease) { node.textContent = recordedCopy; return; }
      node.textContent = document.documentElement.lang.startsWith("zh")
        ? "此下载候选没有完整试玩验证记录；下方六月构建记录只适用于六月版本。"
        : "A complete playtest is not verified for this candidate. The June build record below applies only to the June version.";
    };
    releaseRefreshCallbacks.push(refresh);
    refresh();
  });
  bindLatestReleaseMeta();
})();
