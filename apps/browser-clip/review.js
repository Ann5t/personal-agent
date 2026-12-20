import { excerpt } from "./excerpt.js";

const byId = (id) => document.getElementById(id);
const site = byId("site"),
  intro = byId("intro"),
  preview = byId("preview");
const draft = byId("excerpt"),
  copy = byId("copy"),
  notice = byId("notice");
const detach = byId("detach"),
  article = byId("article");
const stale = "页面已切换，请在目标页面重新打开扩展。";
const blocked = "这个页面无法摘录。请打开普通网页，再点击扩展。";
let current,
  origin,
  invalid = false;

function stop(message) {
  invalid = true;
  preview.hidden = intro.hidden = detach.hidden = true;
  draft.value = "";
  site.textContent = "";
  notice.textContent = message;
}
async function samePage() {
  const tab = await chrome.tabs.get(current.id);
  if (
    invalid ||
    tab.windowId !== current.windowId ||
    !tab.active ||
    tab.url !== current.url ||
    tab.pendingUrl ||
    tab.status !== "complete"
  )
    throw Error(stale);
}
function refresh() {
  copy.disabled = !draft.value.trim();
  byId("length").textContent =
    draft.value.length.toLocaleString("zh-CN") + " 字符";
  copy.textContent = "复制摘录";
  notice.textContent = "";
}
async function read(mode) {
  article.disabled = true;
  try {
    await samePage();
    const [frame] = await chrome.scripting.executeScript({
      target: { tabId: current.id },
      func: excerpt,
      args: [mode, current.url],
      world: "ISOLATED",
    });
    await samePage();
    const data = frame?.result;
    if (frame?.frameId !== 0 || !data) return stop(blocked);
    if (data.error) return stop(data.error);
    if (data.empty && mode === "selection") {
      intro.hidden = false;
      article.disabled = false;
      return;
    }
    if (!data.text) return stop(blocked);
    intro.hidden = true;
    preview.hidden = false;
    byId("kind").textContent = mode === "selection" ? "选中文字" : "本页正文";
    draft.value = data.text;
    refresh();
  } catch (e) {
    stop(e.message === stale ? stale : blocked);
  }
}
async function start() {
  try {
    const [tab] = await chrome.tabs.query({
      active: true,
      currentWindow: true,
    });
    current = tab;
    const url = new URL(current.url);
    if (
      current.incognito ||
      !/^https?:$/.test(url.protocol) ||
      url.username ||
      url.password
    ) {
      return stop(blocked);
    }
    origin = url.hostname;
    site.textContent = origin;
    chrome.tabs.onUpdated.addListener((id, change) => {
      if (id === current.id && (change.url || change.status === "loading"))
        stop(stale);
    });
    chrome.tabs.onRemoved.addListener((id) => {
      if (id === current.id) stop(stale);
    });
    // Only offer detaching when a second tab exists.
    if (
      current.index > 0 ||
      (await chrome.tabs.query({ windowId: current.windowId, index: 1 })).length
    ) {
      detach.hidden = false;
    }
    await read("selection");
  } catch {
    stop(blocked);
  }
}
detach.addEventListener("click", async () => {
  try {
    await samePage();
    await chrome.windows.create({
      tabId: current.id,
      focused: true,
      type: "normal",
    });
    window.close();
  } catch {
    stop("未移动标签页。请在目标网页重新打开扩展。");
  }
});
article.addEventListener("click", () => read("article"));
draft.addEventListener("input", refresh);
copy.addEventListener("click", async () => {
  try {
    await samePage();
  } catch {
    return stop(stale);
  }
  if (copy.disabled || invalid) return;
  const text = "个人助手 · 网页摘录\n" + origin + "\n\n" + draft.value.trim();
  try {
    await navigator.clipboard.writeText(text);
    copy.textContent = "已复制";
    notice.textContent = "在电脑端的对话输入框按 Ctrl + V，核对后添加。";
  } catch {
    notice.textContent = "无法复制。可在上面的摘录框中手动选择文字。";
  }
});
start();
