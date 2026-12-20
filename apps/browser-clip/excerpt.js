// Runs once in the active tab's isolated world, in its main frame only.
// Keep this function self-contained. No page hooks, fetches or storage.
export function excerpt(mode, expected) {
  const fail = (error) => ({ error });
  if (
    window !== window.top ||
    location.href !== expected ||
    !/^https?:$/.test(location.protocol)
  ) {
    return fail("页面已切换，请在目标页面重新打开扩展。");
  }
  const form =
    'input,textarea,select,button,form,option,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[role="searchbox"]';
  const exclude =
    form +
    ',script,style,noscript,template,canvas,iframe,object,embed,svg,video,audio,[hidden],[inert],[aria-hidden="true"]';
  const selection = window.getSelection();
  let range;
  if (mode === "selection") {
    if (document.activeElement?.closest(form + ",iframe")) {
      return fail("请在网页正文中选择文字。输入框和内嵌页面不参与摘录。");
    }
    if (!selection || selection.isCollapsed || !selection.rangeCount)
      return { empty: true };
    range = selection.getRangeAt(0);
    if (
      range.startContainer.getRootNode() !== document ||
      range.endContainer.getRootNode() !== document
    ) {
      return fail("无法核对这段选文，请在网页正文中重新选择。");
    }
  }
  const article =
    document.querySelector("article") ||
    document.querySelector('main,[role="main"]');
  const base = range?.commonAncestorContainer || article || document.body;
  if (!base) return fail("页面还没准备好，请稍后重试。");
  const skip = range
    ? exclude
    : exclude +
      ',nav,aside,footer,[role="navigation"],[role="complementary"],[role="banner"]';
  const tooLong = "内容太长。请选中需要的几段，再打开扩展。";
  let visited = 0,
    last,
    lastCell,
    space = false,
    out = "";
  const visible = new WeakMap();
  const show = (el) => {
    if (visible.has(el)) return visible.get(el);
    const style = getComputedStyle(el);
    const ok =
      style.visibility === "visible" &&
      style.display !== "none" &&
      style.contentVisibility !== "hidden" &&
      Number(style.opacity) > 0 &&
      !["disc", "circle", "square"].includes(
        style.getPropertyValue("-webkit-text-security"),
      ) &&
      style.clip === "auto" &&
      !(style.clipPath && style.clipPath !== "none") &&
      !el.matches(skip) &&
      (!el.parentElement || show(el.parentElement));
    visible.set(el, ok);
    return ok;
  };
  const walk = document.createTreeWalker(base, NodeFilter.SHOW_TEXT);
  const box = document.createRange();
  let node = base.nodeType === Node.TEXT_NODE ? base : walk.nextNode();
  for (; node; node = walk.nextNode()) {
    if (++visited > 24000) return fail(tooLong);
    if (range && !range.intersectsNode(node)) continue;
    const el = node.parentElement;
    if (!el || !show(el)) continue;
    const start = node === range?.startContainer ? range.startOffset : 0;
    const end = node === range?.endContainer ? range.endOffset : node.length;
    if (end <= start) continue;
    if (end - start > 48000) return fail(tooLong);
    const value = node.substringData(start, end - start).replace(/\s+/g, " ");
    if (!value.trim()) {
      space = true;
      continue;
    }
    box.setStart(node, start);
    box.setEnd(node, end);
    const rect = box.getBoundingClientRect();
    if (
      rect.width < 1 ||
      rect.height < 1 ||
      rect.right + scrollX <= 0 ||
      rect.bottom + scrollY <= 0
    )
      continue;
    const block = el.closest(
      "h1,h2,h3,h4,h5,h6,p,li,blockquote,div,tr,pre,section,article,figcaption,dt,dd",
    );
    const cell = el.closest("td,th");
    // Preserve words split across inline tags, e.g. 17:<em>20</em>.
    const nextLine = block !== last || node.previousSibling?.nodeName === "BR";
    const join = !out
      ? ""
      : nextLine
        ? "\n"
        : cell !== lastCell
          ? "\t"
          : space || value.startsWith(" ")
            ? " "
            : "";
    out += join + value.trim();
    lastCell = cell;
    space = value.endsWith(" ");
    if (out.length > 48000) return fail(tooLong);
    last = block;
  }
  const text = out.trim();
  return text
    ? { text }
    : fail("没有可核对的正文。请选中普通网页上的文字再试。");
}
