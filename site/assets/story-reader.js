(() => {
  const escapeHtml = (value) =>
    String(value)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");

  const renderInlineMarkdown = (value) => {
    let html = escapeHtml(value);
    const codeTokens = [];
    html = html.replace(/`([^`]+)`/g, (_match, code) => {
      const token = `@@CODE${codeTokens.length}@@`;
      codeTokens.push(`<code>${code}</code>`);
      return token;
    });
    html = html.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g, (_match, label, href) => {
      const url = String(href || "").trim();
      if (!url || /^(?:javascript|data):/i.test(url)) {
        return label;
      }
      return `<a href="${url}">${label}</a>`;
    });
    html = html.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
    html = html.replace(/\*([^*]+)\*/g, "<em>$1</em>");
    codeTokens.forEach((tokenHtml, index) => {
      html = html.replaceAll(`@@CODE${index}@@`, tokenHtml);
    });
    return html;
  };

  const renderMarkdown = (markdown) => {
    const lines = String(markdown || "").replace(/\r\n?/g, "\n").split("\n");
    const html = [];
    let paragraph = [];
    let listType = "";
    let inBlockquote = false;
    let inFence = false;
    let fenceLines = [];

    const closeParagraph = () => {
      if (!paragraph.length) return;
      html.push(`<p>${renderInlineMarkdown(paragraph.join(" "))}</p>`);
      paragraph = [];
    };

    const closeList = () => {
      if (!listType) return;
      html.push(`</${listType}>`);
      listType = "";
    };

    const closeBlockquote = () => {
      if (!inBlockquote) return;
      closeParagraph();
      closeList();
      html.push("</blockquote>");
      inBlockquote = false;
    };

    const openList = (nextType) => {
      if (listType === nextType) return;
      closeList();
      html.push(`<${nextType}>`);
      listType = nextType;
    };

    lines.forEach((line) => {
      if (line.trim().startsWith("```")) {
        closeParagraph();
        closeList();
        closeBlockquote();
        if (inFence) {
          html.push(`<pre><code>${escapeHtml(fenceLines.join("\n"))}</code></pre>`);
          fenceLines = [];
          inFence = false;
        } else {
          inFence = true;
        }
        return;
      }

      if (inFence) {
        fenceLines.push(line);
        return;
      }

      const trimmed = line.trim();
      if (!trimmed) {
        closeParagraph();
        closeList();
        closeBlockquote();
        return;
      }

      const blockquoteMatch = trimmed.match(/^>\s?(.*)$/);
      if (blockquoteMatch) {
        closeParagraph();
        closeList();
        if (!inBlockquote) {
          html.push("<blockquote>");
          inBlockquote = true;
        }
        paragraph.push(blockquoteMatch[1]);
        return;
      }

      closeBlockquote();

      const headingMatch = trimmed.match(/^(#{1,4})\s+(.+)$/);
      if (headingMatch) {
        closeParagraph();
        closeList();
        const level = headingMatch[1].length;
        html.push(`<h${level}>${renderInlineMarkdown(headingMatch[2])}</h${level}>`);
        return;
      }

      const unorderedMatch = trimmed.match(/^[-*]\s+(.+)$/);
      if (unorderedMatch) {
        closeParagraph();
        openList("ul");
        html.push(`<li>${renderInlineMarkdown(unorderedMatch[1])}</li>`);
        return;
      }

      const orderedMatch = trimmed.match(/^\d+\.\s+(.+)$/);
      if (orderedMatch) {
        closeParagraph();
        openList("ol");
        html.push(`<li>${renderInlineMarkdown(orderedMatch[1])}</li>`);
        return;
      }

      closeList();
      paragraph.push(trimmed);
    });

    if (inFence) {
      html.push(`<pre><code>${escapeHtml(fenceLines.join("\n"))}</code></pre>`);
    }
    closeParagraph();
    closeList();
    closeBlockquote();
    return html.join("\n");
  };

  const chapterSlug = (src) =>
    String(src || "")
      .trim()
      .replace(/^.*\//, "")
      .replace(/\.md$/i, "");

  const bindStoryReader = () => {
    const reader = document.querySelector("[data-story-reader]");
    if (!reader || typeof window.fetch !== "function") {
      return;
    }

    const buttons = Array.from(reader.querySelectorAll("[data-story-src]"));
    const status = reader.querySelector("[data-story-status]");
    const content = reader.querySelector("[data-story-content]");
    const panel = reader.querySelector(".reader-panel");
    const navDetails = reader.querySelector(".reader-nav-details");
    const pager = reader.querySelector("[data-story-pager]");
    const prevButton = reader.querySelector("[data-story-prev]");
    const nextButton = reader.querySelector("[data-story-next]");
    if (!buttons.length || !status || !content || !panel) {
      return;
    }

    if (typeof panel.removeAttribute === "function") {
      panel.removeAttribute("aria-live");
    }
    if (typeof status.setAttribute === "function") {
      status.setAttribute("aria-live", "polite");
      status.setAttribute("aria-atomic", "true");
    }

    const cache = new Map();
    let requestId = 0;
    let activeFetchController = null;

    const setPagerVisibility = (visible, activeButton) => {
      if (!pager || !prevButton || !nextButton) return;
      if (!visible || !activeButton) {
        pager.hidden = true;
        prevButton.hidden = true;
        nextButton.hidden = true;
        return;
      }
      const index = buttons.indexOf(activeButton);
      const prevTarget = index > 0 ? buttons[index - 1] : null;
      const nextTarget = index >= 0 && index < buttons.length - 1 ? buttons[index + 1] : null;
      if (prevTarget) {
        prevButton.hidden = false;
        prevButton.textContent = `← 上一章：${prevTarget.textContent.trim()}`;
      } else {
        prevButton.hidden = true;
      }
      if (nextTarget) {
        nextButton.hidden = false;
        nextButton.textContent = `下一章：${nextTarget.textContent.trim()} →`;
      } else {
        nextButton.hidden = true;
      }
      pager.hidden = prevButton.hidden && nextButton.hidden;
    };

    const navSummary = navDetails && typeof navDetails.querySelector === "function" ? navDetails.querySelector("summary") : null;
    const progressNode = reader.querySelector("[data-story-progress]");

    const setStatus = (message, state, activeButton) => {
      status.textContent = message;
      if (state === "error" || state === "empty") {
        if (typeof status.setAttribute === "function") status.setAttribute("role", "alert");
      } else {
        if (typeof status.removeAttribute === "function") status.removeAttribute("role");
        if (typeof status.setAttribute === "function") {
          status.setAttribute("aria-live", "polite");
          status.setAttribute("aria-atomic", "true");
        }
      }
      reader.setAttribute("data-reader-state", state);
      panel.setAttribute("aria-busy", state === "loading" ? "true" : "false");
      setPagerVisibility(state === "ready", activeButton);
    };

    const setActiveButton = (activeButton) => {
      buttons.forEach((button) => {
        const isActive = button === activeButton;
        button.classList.toggle("is-active", isActive);
        button.setAttribute("aria-pressed", isActive ? "true" : "false");
      });
      const activeIndex = buttons.indexOf(activeButton);
      if (navSummary && activeButton) {
        const title = String(activeButton.textContent || "").trim();
        navSummary.textContent = activeIndex >= 0
          ? `章节目录 · 当前：${title} (${activeIndex + 1}/${buttons.length})`
          : "章节目录 · 四卷十五章、间章与尾声";
      }
      if (progressNode && activeIndex >= 0) {
        progressNode.textContent = `第 ${activeIndex + 1} / ${buttons.length} 章`;
      }
    };

    const syncChapterQuery = (src, pushHistory = false) => {
      const slug = chapterSlug(src);
      if (!slug || !window.history) return;
      const method = pushHistory && typeof window.history.pushState === "function"
        ? "pushState"
        : typeof window.history.replaceState === "function"
          ? "replaceState"
          : "";
      if (!method) return;
      try {
        const url = new URL(window.location.href);
        if (url.searchParams.get("chapter") === slug) return;
        url.searchParams.set("chapter", slug);
        const nextRelative = `${url.pathname}${url.search}${url.hash}`;
        window.history[method]({ chapter: slug }, "", nextRelative);
      } catch {
        // Ignore non-standard location environments.
      }
    };

    const resolveButtonFromQuery = (defaultSrc) => {
      try {
        const params = new URLSearchParams(window.location.search || "");
        const requested = String(params.get("chapter") || "").trim();
        if (requested) {
          const matched = buttons.find((button) => {
            const src = String(button.getAttribute("data-story-src") || "").trim();
            return src === requested || chapterSlug(src) === requested || chapterSlug(src) === chapterSlug(requested);
          });
          if (matched) return { button: matched, fromQuery: true };
        }
      } catch {
        // Ignore malformed URL query.
      }
      const fallback = buttons.find((button) => button.getAttribute("data-story-src") === defaultSrc) || buttons[0];
      return { button: fallback, fromQuery: false };
    };

    const focusRecoveryOrPanel = () => {
      const retryControl = reader.querySelector("[data-story-retry]");
      if (retryControl && typeof retryControl.focus === "function") {
        retryControl.focus({ preventScroll: true });
      } else if (typeof panel.focus === "function") {
        panel.focus({ preventScroll: true });
      }
    };

    const loadChapter = async (button, options = {}) => {
      const { userInitiated = false, syncQuery = false } = options;
      const src = String(button.getAttribute("data-story-src") || "").trim();
      if (!src) {
        return;
      }

      if (userInitiated && navDetails && navDetails.open) {
        navDetails.open = false;
      }
      if (userInitiated || syncQuery) {
        syncChapterQuery(src, userInitiated);
      }
      if (userInitiated) {
        if (!panel.hasAttribute("tabindex")) {
          panel.setAttribute("tabindex", "-1");
        }
        if (typeof panel.scrollIntoView === "function") {
          const reduced = Boolean(window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
          panel.scrollIntoView({ block: "start", behavior: reduced ? "instant" : "smooth" });
        }
      }

      const currentRequest = requestId + 1;
      requestId = currentRequest;
      if (activeFetchController) {
        activeFetchController.abort();
        activeFetchController = null;
      }
      setActiveButton(button);
      content.innerHTML = "";
      const original = reader.querySelector("[data-story-original]");
      if (original) original.setAttribute("href", src);
      setStatus(`正在加载：${button.textContent.trim()}`, "loading", button);

      try {
        let markdown;
        if (cache.has(src)) {
          markdown = cache.get(src);
        } else {
          const controller = typeof AbortController === "function" ? new AbortController() : null;
          activeFetchController = controller;
          try {
            const fetchInit = controller ? { signal: controller.signal } : undefined;
            const response = await (fetchInit ? window.fetch(src, fetchInit) : window.fetch(src));
            if (!response.ok) {
              throw new Error(`HTTP ${response.status}`);
            }
            markdown = await response.text();
          } finally {
            if (activeFetchController === controller) {
              activeFetchController = null;
            }
          }
        }

        if (currentRequest !== requestId) {
          return;
        }
        cache.set(src, markdown);

        if (!String(markdown).trim()) {
          setStatus(`当前章节暂无内容：${button.textContent.trim()}。可查看原文或重试。`, "empty", button);
          if (userInitiated) {
            focusRecoveryOrPanel();
          }
          return;
        }
        content.innerHTML = renderMarkdown(markdown);
        setStatus(`已加载：${button.textContent.trim()}`, "ready", button);
        if (userInitiated) {
          const heading = typeof content.querySelector === "function" ? content.querySelector("h1, h2, h3") : null;
          if (heading && typeof heading.setAttribute === "function" && typeof heading.focus === "function") {
            heading.setAttribute("tabindex", "-1");
            heading.focus({ preventScroll: true });
          } else if (typeof panel.focus === "function") {
            panel.focus({ preventScroll: true });
          }
        }
      } catch (err) {
        if (currentRequest !== requestId || (err && err.name === "AbortError")) {
          return;
        }
        const localHint = window.location.protocol === "file:"
          ? "请通过 GitHub Pages 或本地静态服务器打开页面；浏览器通常会拦截 file:// 下的章节加载。"
          : "请确认当前静态站点服务仍在运行，或打开正文索引查看原始 markdown。";
        content.innerHTML = "";
        setStatus(`加载失败：${button.textContent.trim()}。${localHint}`, "error", button);
        if (userInitiated) {
          focusRecoveryOrPanel();
        }
      }
    };

    buttons.forEach((button) => {
      button.setAttribute("aria-pressed", "false");
      button.addEventListener("click", () => loadChapter(button, { userInitiated: true }));
    });

    if (prevButton) {
      prevButton.addEventListener("click", () => {
        const currentIndex = buttons.findIndex((button) => button.getAttribute("aria-pressed") === "true");
        if (currentIndex > 0) {
          loadChapter(buttons[currentIndex - 1], { userInitiated: true });
        }
      });
    }
    if (nextButton) {
      nextButton.addEventListener("click", () => {
        const currentIndex = buttons.findIndex((button) => button.getAttribute("aria-pressed") === "true");
        if (currentIndex >= 0 && currentIndex < buttons.length - 1) {
          loadChapter(buttons[currentIndex + 1], { userInitiated: true });
        }
      });
    }

    const retry = reader.querySelector("[data-story-retry]");
    if (retry) {
      retry.addEventListener("click", () => {
        const selected = buttons.find((button) => button.getAttribute("aria-pressed") === "true");
        if (!selected) return;
        cache.delete(selected.getAttribute("data-story-src"));
        loadChapter(selected, { userInitiated: true });
      });
    }

    if (navDetails && typeof navDetails.addEventListener === "function") {
      navDetails.addEventListener("focusout", (event) => {
        if (!navDetails.open) return;
        const nextTarget = event && event.relatedTarget;
        if (nextTarget && typeof navDetails.contains === "function" && !navDetails.contains(nextTarget)) {
          navDetails.open = false;
        }
      });
    }

    if (typeof document.addEventListener === "function") {
      document.addEventListener("click", (event) => {
        if (!event || event.defaultPrevented || !navDetails || !navDetails.open) return;
        const target = event.target;
        if (target && typeof navDetails.contains === "function" && !navDetails.contains(target)) {
          navDetails.open = false;
        }
      });

      document.addEventListener("keydown", (event) => {
        if (!event || event.defaultPrevented) return;
        if (event.key === "Escape" && navDetails && navDetails.open) {
          navDetails.open = false;
          if (navSummary && typeof navSummary.focus === "function") {
            navSummary.focus();
          }
          return;
        }
        if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        const target = event.target;
        const tag = target && target.tagName ? String(target.tagName).toUpperCase() : "";
        if (
          tag === "INPUT"
          || tag === "TEXTAREA"
          || tag === "SELECT"
          || tag === "PRE"
          || tag === "CODE"
          || tag === "A"
          || tag === "BUTTON"
          || tag === "SUMMARY"
          || (target && target.isContentEditable)
          || (target && typeof target.closest === "function" && target.closest("pre, code, a, button, summary"))
        ) {
          return;
        }
        if (navDetails && navDetails.open && typeof navDetails.contains === "function" && navDetails.contains(target)) return;
        const currentIndex = buttons.findIndex((button) => button.getAttribute("aria-pressed") === "true");
        if (event.key === "ArrowLeft" && currentIndex > 0) {
          loadChapter(buttons[currentIndex - 1], { userInitiated: true });
        } else if (event.key === "ArrowRight" && currentIndex >= 0 && currentIndex < buttons.length - 1) {
          loadChapter(buttons[currentIndex + 1], { userInitiated: true });
        }
      });
    }

    const defaultSrc = String(reader.getAttribute("data-story-default") || "").trim();
    const defaultButton = buttons.find((button) => button.getAttribute("data-story-src") === defaultSrc) || buttons[0];
    document.querySelectorAll("[data-story-start]").forEach((link) => {
      link.addEventListener("click", (event) => {
        if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        if (typeof event.preventDefault === "function") {
          event.preventDefault();
        }
        loadChapter(defaultButton, { userInitiated: true });
      });
    });

    if (typeof window.addEventListener === "function") {
      window.addEventListener("popstate", () => {
        const resolved = resolveButtonFromQuery(defaultSrc);
        if (resolved.button && resolved.button.getAttribute("aria-pressed") !== "true") {
          loadChapter(resolved.button);
        }
      });
    }

    const initial = resolveButtonFromQuery(defaultSrc);
    loadChapter(initial.button, { syncQuery: initial.fromQuery });
  };

  bindStoryReader();
})();
