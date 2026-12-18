const { chromium } = require("playwright-core");
const { pathToFileURL } = require("url"),
  path = require("path"),
  assert = require("node:assert/strict");
(async () => {
  const browser = await chromium.launch({
    executablePath:
      process.env.EDGE_PATH ||
      "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
    headless: true,
  });
  try {
    for (let [width, height] of [
      [1280, 820],
      [390, 760],
      [690, 395],
      [760, 900],
    ]) {
      for (let mode of ["A", "B"]) {
        const page = await browser.newPage({
          viewport: { width, height },
          deviceScaleFactor: 0.72,
        });
        const errors = [];
        page.on("pageerror", (e) => errors.push(e.message));
        page.setDefaultTimeout(2200);
        const act = async (a) => {
          const l = '[data-do="' + a + '"]:visible';
          let pane = page.locator("#pane " + l);
          await ((await pane.count()) ? pane : page.locator(l)).first().click();
        };
        const has = async (t) =>
          assert.ok((await page.locator("body").innerText()).includes(t), t);
        const input = page.locator("#input");
        await page.goto(
          pathToFileURL(path.resolve("prototypes/paths/index.html")).href +
            "#" +
            mode,
        );
        if (process.env.CAPTURE)
          await page.screenshot({
            path: "target/ux-tools/" + mode + width + ".png",
          });
        assert.ok(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth,
          ),
        );
        await input.fill("待续草稿");
        await act("news");
        await act("room:4");
        await input.fill("怎么复习？");
        await act("send");
        await has("隔天");
        await act("back");
        assert.equal(await input.inputValue(), "待续草稿");
        await act("room:0");
        await has("B307");
        await page.locator(".cite").first().click();
        await has("原通知中的时间");
        await act("doc:0");
        await has("A201");
        await act("close");
        await page.keyboard.press("Control+k");
        await page.fill("#find", "无匹配测试");
        await has("没有找到");
        await page.fill("#find", "均值");
        await act("room:3");
        await act("restore");
        await page.locator(".answer h2").first().selectText();
        await page.locator("#ask").click();
        await page.fill("#follow", "什么意思");
        await act("follow");
        await has("分散程度");
        await act("close");
        await act("guide");
        await act("task");
        await act("run");
        await act("adjust");
        await act("network");
        await input.fill("离线草稿");
        await act("send");
        await has("尚未发送");
        await page.reload();
        assert.equal(await input.inputValue(), "离线草稿");
        await act("network");
        await act("guide");
        await act("task");
        await act("stop");
        await act("run");
        await act("finish");
        await act("room:1");
        await has("0.31");
        await act("news");
        await act("bring");
        await act("bringTo:0");
        assert.match(await input.inputValue(), /引用/);
        await act("guide");
        await act("connect");
        await act("connectOk");
        await act("guide");
        await act("reset");
        await act("resetOk");
        await input.fill("实验时间");
        await act("send");
        if (mode == "A") await act("optics");
        await has("B307");
        assert.deepEqual(errors, []);
        console.log(mode, width, "OK");
        await page.close();
      }
    }
  } finally {
    await browser.close();
  }
})();
