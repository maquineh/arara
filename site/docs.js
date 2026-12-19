(() => {
  "use strict";

  function start() {
    const pt = document.documentElement.lang.toLowerCase().startsWith("pt");
    const byId = id => document.getElementById(id);
    const dialog = byId("search");
    const input = byId("search-query");
    const results = byId("search-results");
    const toggle = byId("nav-toggle");
    const sidebar = byId("sidebar");

    function menu(open) {
      document.body.classList.toggle("menu-open", open);
      toggle?.setAttribute("aria-expanded", String(open));
    }
    toggle?.addEventListener("click", () => menu(!document.body.classList.contains("menu-open")));
    byId("shade")?.addEventListener("click", () => menu(false));
    sidebar?.addEventListener("click", event => {
      if (event.target.closest("a")) menu(false);
    });

    const normalize = text => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
    const popular = ["cli", "orm", "login", "sdk", "portal", "kubernetes"];
    let pages;
    let loading = false;
    let selected = -1;

    function message(text) {
      const p = document.createElement("p");
      p.className = "message";
      p.setAttribute("role", "status");
      p.textContent = text;
      results.replaceChildren(p);
      selected = -1;
      input.removeAttribute("aria-activedescendant");
    }

    function select(index, scroll = true) {
      const items = results.querySelectorAll(".hit");
      if (!items.length) return;
      selected = (index + items.length) % items.length;
      items.forEach((item, i) => {
        item.classList.toggle("selected", i === selected);
        item.setAttribute("aria-selected", String(i === selected));
      });
      input.setAttribute("aria-activedescendant", items[selected].id);
      if (scroll) items[selected].scrollIntoView({block: "nearest"});
    }

    function render() {
      if (!pages) return;
      const query = normalize(input.value.trim());
      const terms = query.split(/\s+/).filter(Boolean);
      const matches = [];
      for (const entry of pages) {
        const {title, headings, text, group, page} = entry;
        let score;
        if (!terms.length) {
          const rank = popular.indexOf(page.url.split("/").filter(Boolean).at(-1));
          score = rank < 0 ? 0 : popular.length - rank;
        } else {
          if (!terms.every(word => [title, headings, group, text].some(field => field.includes(word)))) continue;
          score = title === query ? 150 : title.startsWith(query) ? 90 : title.includes(query) ? 65 : 0;
          if (headings.includes(query)) score += 30;
          if (text.includes(query)) score += 12;
          for (const word of terms) {
            score += title.includes(word) ? 15 : headings.includes(word) ? 6 : group.includes(word) ? 3 : 1;
          }
        }
        matches.push({entry, score});
      }
      if (!matches.length) {
        message(pt ? "Nenhum resultado. Tente outro termo." : "No results. Try another search term.");
        return;
      }
      results.replaceChildren();
      matches.sort((a, b) => b.score - a.score).slice(0, terms.length ? 12 : 6).forEach(({entry}, index) => {
        const {page, text} = entry;
        const match = text.indexOf(query);
        const offset = match >= 0 ? match : text.indexOf(terms.find(word => text.includes(word)) || "");
        const from = offset > 50 ? text.lastIndexOf(" ", offset - 40) + 1 : 0;
        const excerpt = (from ? "…" : "") + page.text.slice(from, from + 150) +
          (page.text.length > from + 150 ? "…" : "");
        const hit = document.createElement("a");
        hit.className = "hit";
        hit.id = "search-hit-" + index;
        hit.href = page.url;
        hit.setAttribute("role", "option");
        for (const [tag, content] of [["span", page.group], ["strong", page.title], ["small", excerpt]]) {
          const child = document.createElement(tag);
          child.textContent = content;
          hit.append(child);
        }
        hit.addEventListener("pointermove", () => select(index, false));
        hit.addEventListener("focus", () => select(index, false));
        hit.addEventListener("click", () => dialog.close());
        results.append(hit);
      });
      results.scrollTop = 0;
      select(0, false);
    }

    async function openSearch() {
      if (!dialog || !input || !results) return;
      menu(false);
      if (!dialog.open) {
        input.value = "";
        dialog.showModal();
      }
      input.focus();
      input.select();
      if (pages) return render();
      if (loading) return;
      loading = true;
      message(pt ? "Carregando guias…" : "Loading guides…");
      try {
        const response = await fetch(document.body.dataset.search);
        if (!response.ok) throw new Error("Search index unavailable");
        const data = await response.json();
        pages = data.filter(page => page.url.startsWith("/arara/")).map(page => ({
          page, title: normalize(page.title), group: normalize(page.group),
          headings: normalize(page.headings.join(" ")), text: normalize(page.text)
        }));
        render();
      } catch {
        message(pt ? "A busca falhou. Feche e abra novamente para tentar outra vez." :
          "Search is unavailable. Close and reopen to try again.");
      } finally {
        loading = false;
      }
    }

    byId("search-open")?.addEventListener("click", openSearch);
    byId("search-close")?.addEventListener("click", () => dialog.close());
    dialog?.addEventListener("click", event => {
      if (event.target !== dialog) return;
      const rect = dialog.getBoundingClientRect();
      if (event.clientX < rect.left || event.clientX > rect.right ||
          event.clientY < rect.top || event.clientY > rect.bottom) dialog.close();
    });
    results?.setAttribute("role", "listbox");
    input?.setAttribute("role", "combobox");
    input?.setAttribute("aria-controls", "search-results");
    input?.setAttribute("aria-autocomplete", "list");
    input?.setAttribute("aria-expanded", "true");
    input?.addEventListener("input", render);
    input?.addEventListener("keydown", event => {
      if (event.isComposing) return;
      if (event.key === "ArrowUp" || event.key === "ArrowDown") {
        event.preventDefault();
        select(selected + (event.key === "ArrowDown" ? 1 : -1));
      } else if (event.key === "Enter") {
        event.preventDefault();
        results.querySelector(".hit.selected")?.click();
      }
    });
    document.addEventListener("keydown", event => {
      if (event.isComposing || event.defaultPrevented || event.altKey) return;
      if (event.key === "Escape") {
        if (dialog?.open) dialog.close();
        else if (document.body.classList.contains("menu-open")) {
          menu(false);
          toggle?.focus();
        }
        return;
      }
      const shortcut = event.metaKey || event.ctrlKey;
      const editing = event.target.isContentEditable || event.target.matches("input, textarea, select");
      if ((shortcut && event.key.toLowerCase() === "k") || (!shortcut && !editing && event.key === "/")) {
        event.preventDefault();
        openSearch();
      }
    });

    document.querySelectorAll(".snippet .copy").forEach(button => {
      const code = button.closest(".snippet").querySelector("pre > code");
      if (!code) return;
      const original = button.getAttribute("aria-label");
      let timer;
      button.addEventListener("click", async () => {
        let copied = false;
        try {
          await navigator.clipboard.writeText(code.textContent);
          copied = true;
        } catch {
          const selection = getSelection();
          selection.selectAllChildren(code);
          copied = document.execCommand("copy");
          if (copied) selection.removeAllRanges();
        }
        clearTimeout(timer);
        const feedback = copied ? (pt ? "Copiado!" : "Copied!") : (pt ? "Copie a seleção" : "Copy selection");
        button.dataset.feedback = feedback;
        button.setAttribute("aria-label", feedback);
        button.classList.toggle("copied", copied);
        timer = setTimeout(() => {
          button.classList.remove("copied");
          delete button.dataset.feedback;
          button.setAttribute("aria-label", original);
        }, 1800);
      });
    });

    const sections = [...document.querySelectorAll('.toc a[href^="#"]')]
      .map(link => [link, byId(decodeURIComponent(link.hash.slice(1)))])
      .filter(([, section]) => section);
    if (sections.length) {
      const update = () => {
        let current = sections[0][0];
        for (const [link, section] of sections) {
          if (section.getBoundingClientRect().top <= 110) current = link;
        }
        for (const [link] of sections) link.classList.toggle("current", link === current);
      };
      update();
      window.addEventListener("scroll", update, {passive: true});
    }
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
