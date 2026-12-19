import { fileIo } from '@kit.CoreFileKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { window } from '@kit.ArkUI';
import { FrameCallback, KeyboardAvoidMode as Avoid } from '@ohos.arkui.UIContext';
import nativeChat from 'libpachat.so';
import { Edges } from './Edges';
import { Keyboard } from './Keyboard';
import { Touch } from './Touch';

class PaintFrame extends FrameCallback {
  private paint: () => void;
  constructor(paint: () => void) { super(); this.paint = paint; }
  onFrame(_time: number): void { this.paint(); }
}

class ChatSurface extends XComponentController {
  created: (id: string) => void = () => {};
  changed: (rect: SurfaceRect) => void = () => {};
  destroyed: () => void = () => {};
  onSurfaceCreated(id: string): void { this.created(id); }
  onSurfaceChanged(_id: string, rect: SurfaceRect): void { this.changed(rect); }
  onSurfaceDestroyed(_id: string): void { this.destroyed(); }
}

@Entry
@Component
struct Index {
  @State private failure: string = '';
  @State private pad: number[] = [0, 0, 0, 0];
  @State private paper: string = '#FCFCFA';
  @StorageProp('hostDark') @Watch('updateTheme') private hostDark: boolean = false;
  private lastPaper: number = -1;
  private controller: ChatSurface = new ChatSurface();
  private edges: Edges = new Edges();
  private touch: Touch = new Touch();
  private keyboard: Keyboard = new Keyboard(() => { this.redraw(); this.sample(); });
  private win?: window.Window;
  private area?: Area;
  private surfaceId: string = '';
  private sides: number[] = [0, 0];
  private active: boolean = true;
  private frameGeneration: number = 0;
  private cancelFrame(): void {
    clearTimeout(this.alarm);
    this.frameGeneration++;
    this.waiting = false;
  }
  private alive: boolean = true;
  private w: number = 0;
  private h: number = 0;
  private waiting: boolean = false;
  private alarm: number = -1;
  private settle: number = -1;
  private collect: boolean = nativeChat.diagnostics() === 1;
  private probe: number = -1;
  private retry: number = 0;
  private lastSize: number = 0;
  // Sample our own application window, never the display, keyboard or another
  // app. Only colour swatches from the top/bottom edges leave the PixelMap.
  private edgeColors(): string {
    if (!this.collect || !this.win) { return ''; }
    try {
      const frame = this.win.snapshotSync();
      try {
        const info = frame.getImageInfoSync();
        const w = info.size.width;
        const h = info.size.height;
        const pixels = new ArrayBuffer(frame.getPixelBytesNumber());
        frame.readPixelsToBufferSync(pixels);
        if (pixels.byteLength !== w * h * 4) { return ''; }
        const rgba = new Uint8Array(pixels);
        const lines: number[][] = [];
        const bars = this.win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
        const nav = this.win.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);
        const top = bars.topRect.height;
        const bottom = Math.max(bars.bottomRect.height, nav.bottomRect.height);
        for (let y of [0, Math.floor(top / 2), top, h - 1 - bottom, h - 1 - Math.floor(bottom / 2), h - 1]) {
          if (y < 0 || y >= h) { continue; }
          const row: number[] = [y];
          for (let f of [0.2, 0.5, 0.8]) {
            const i = (w * y + Math.floor(w * f)) * 4;
            row.push(rgba[i] * 65536 + rgba[i + 1] * 256 + rgba[i + 2]);
          }
          lines.push(row);
        }
        return JSON.stringify({ size: [w, h], format: info.pixelFormat, top: top, bottom: bars.bottomRect.height,
          navigation: nav.bottomRect.height, lines: lines });
      } finally { frame.release(); }
    } catch (_) { return ''; }
  }
  private sample(): void {
    if (!this.collect) { return; }
    clearTimeout(this.probe);
    this.probe = setTimeout(() => {
      const ctx = this.getUIContext().getHostContext();
      if (!ctx || !this.active || !this.alive || !this.edges.metrics || this.failure) { return; }
      const pixels = nativeChat.sample();
      if (!pixels || pixels.byteLength !== this.w * this.h * 4) { return; }
      const path = ctx.cacheDir + '/pa-geometry';
      const mode = fileIo.OpenMode.CREATE | fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.TRUNC;
      try {
        const frame = fileIo.openSync(path + '.rgba', mode);
        try { fileIo.writeSync(frame.fd, pixels); } finally { fileIo.closeSync(frame); }
        const desc = fileIo.openSync(path + '.json', mode);
        try {
          fileIo.writeSync(desc.fd, JSON.stringify({ width: this.w, height: this.h, shape: this.edges.metrics, edges: this.edgeColors() }));
        } finally { fileIo.closeSync(desc); }
      } catch (_) { console.warn('PA sample unavailable'); }
    }, 480);
  }
  private relayout(): void {
    this.layout();
    clearTimeout(this.settle);
    this.settle = setTimeout(() => this.layout(), 220);
  }
  private avoid: () => void = () => { this.relayout(); };

  private updateTheme(): void {
    nativeChat.input(9, this.hostDark ? 1 : 0, 0);
    this.redraw();
  }

  aboutToAppear(): void {
    const ui = this.getUIContext();
    ui.setKeyboardAvoidMode(Avoid.RESIZE);
    const ctx = ui.getHostContext();
    if (!ctx || nativeChat.bindApp(ctx.filesDir) < 0) { this.failure = '无法打开应用目录'; return; }
    this.updateTheme();
    if (!this.collect) {
      for (const ext of ['.json', '.rgba']) {
        const old = ctx.cacheDir + '/pa-geometry' + ext;
        try { if (fileIo.accessSync(old)) { fileIo.unlinkSync(old); } } catch (_) { /* Optional lab cache. */ }
      }
    }
    window.getLastWindow(ctx).then((win: window.Window) => {
      if (!this.alive) { return; }
      this.win = win;
      win.on('avoidAreaChange', this.avoid);
      win.on('windowSizeChange', this.avoid);
      this.layout();
      this.matchBars();
      this.extend(win);
    }).catch(() => { console.warn('PA window unavailable'); });
    this.controller.created = (id: string) => {
      this.surfaceId = id;
      this.connect();
      const rect = this.controller.getXComponentSurfaceRect();
      this.resize(rect);
    };
    this.controller.changed = (rect: SurfaceRect) => { this.resize(rect); };
    this.controller.destroyed = () => {
      this.surfaceId = '';
      this.w = this.h = 0;
      this.cancelFrame();
      nativeChat.surface('');
    };
  }

  private async extend(win: window.Window): Promise<void> {
    // Window-local only. Keep status icons, the Back gesture and physical
    // navigation controls. Request more space only from a gesture indicator.
    try {
      await win.setWindowLayoutFullScreen(true);
      if (!this.alive) { return; }
      const bars = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
      if (bars.bottomRect.height === 0) {
        await win.setSpecificSystemBarEnabled('navigationIndicator', false, false);
      }
    } catch (_) { /* Multi-window hosts may keep both system bars. */ }
    if (this.alive) { this.relayout(); }
  }

  private matchBars(): void {
    const win = this.win;
    if (!win) { return; }
    const rgb = nativeChat.paper();
    if (rgb < 0 || rgb === this.lastPaper) { return; }
    this.lastPaper = rgb;
    this.paper = '#' + rgb.toString(16).padStart(6, '0');
    const onPaper = ((rgb >> 8) & 255) > 127 ? '#000000' : '#FFFFFF';
    try {
      win.setWindowBackgroundColor(this.paper);
      win.setWindowSystemBarProperties({
        statusBarColor: '#00000000', navigationBarColor: '#00000000',
        statusBarContentColor: onPaper, navigationBarContentColor: onPaper
      }).catch(() => { /* The host may control icon contrast. */ });
    } catch (_) { /* Keep the system policy where custom colours are unsupported. */ }
  }

  aboutToDisappear(): void {
    this.alive = false;
    this.edges.invalidate();
    this.win?.off('avoidAreaChange', this.avoid);
    this.win?.off('windowSizeChange', this.avoid);
    clearTimeout(this.settle);
    clearTimeout(this.probe);
    this.touch.cancel();
    this.keyboard.close();
    this.cancelFrame();
    nativeChat.surface('');
  }

  onPageShow(): void { this.active = true; nativeChat.input(8, 1, 0); this.layout(); this.redraw(); }
  onPageHide(): void {
    this.active = false;
    nativeChat.input(8, 0, 0);
    this.cancelFrame();
    this.touch.cancel();
    this.keyboard.close();
  }
  onBackPress(): boolean {
    if (this.edges.imeVisible) {
      this.keyboard.close();
      return true;
    }
    const used = nativeChat.input(7, 0, 0) === 1;
    this.redraw();
    return used;
  }

  private connect(): void {
    const status = nativeChat.surface(this.surfaceId);
    if (status < 0) { this.failure = '无法打开绘图表面 ' + status; return; }
    this.failure = '';
    this.redraw();
  }

  private layout(): void {
    if (!this.area || !this.win || !this.alive || !this.active) { return; }
    const scale = this.getUIContext().vp2px(1);
    try {
      this.edges.read(this.win, this.area, scale, this.avoid, (px: number[]) => {
        this.sample();
        if (this.pad.every((v: number, i: number) => v === px[i] / scale) &&
          this.sides[0] === px[4] && this.sides[1] === px[5]) { this.redraw(); return; }
        this.pad = px.slice(0, 4).map((n: number) => n / scale);
        this.sides = px.slice(4);
        this.redraw();
      });
    } catch (_) { console.warn('PA window insets unavailable'); }
  }

  private resize(rect: SurfaceRect): void {
    if (rect.surfaceWidth < 1 || rect.surfaceHeight < 1) {
      this.w = this.h = 0;
      return;
    }
    this.touch.cancel();
    this.lastSize = Date.now();
    this.retry = 0;
    this.failure = '';
    this.sample();
    this.w = Math.round(rect.surfaceWidth);
    this.h = Math.round(rect.surfaceHeight);
    this.redraw();
  }

  private redraw(): void {
    if (!this.active || !this.alive || this.waiting || !this.surfaceId || !this.w || !this.h || this.failure) { return; }
    clearTimeout(this.alarm);
    this.waiting = true;
    const generation = this.frameGeneration;
    this.getUIContext().postFrameCallback(new PaintFrame(() => {
      if (generation !== this.frameGeneration) { return; }
      this.waiting = false;
      if (!this.active || !this.alive || !this.surfaceId || !this.w || !this.h) { return; }
      const start = Date.now();
      const fling = this.touch.frame();
      const scale = this.getUIContext().vp2px(1);
      const result = nativeChat.render(this.w, this.h, scale, this.sides[0], this.sides[1]);
      // The surface queue can be temporarily unavailable while its size
      // changes. Do not latch this as a fatal error for the next valid size.
      if (result === -5 && Date.now() - this.lastSize < 500) { this.redraw(); return; }
      if (result < 0 && this.retry++ === 0) { this.connect(); return; }
      if (result >= 0) { this.retry = 0; }
      if (result < 0) { this.failure = '绘制失败，点此重试 ' + result; return; }
      if (this.collect && result === 1) {
        hilog.info(0, 'PAFrame', 'size %{public}d x %{public}d sides %{public}d %{public}d draw_ms %{public}d',
          this.w, this.h, this.sides[0], this.sides[1], Date.now() - start);
      }
      if (result === 1) { this.matchBars(); }
      const delay = nativeChat.delay();
      if (fling || result === 2 || delay === 0) { this.redraw(); }
      else if (delay > 0) { this.alarm = setTimeout(() => { this.redraw(); }, delay); }
    }));
  }

  build() {
    Stack({ alignContent: Alignment.TopStart }) {
      Stack({ alignContent: Alignment.TopStart }) {
      XComponent({ id: 'chat', type: XComponentType.TEXTURE, controller: this.controller })
        .width('100%').height('100%').renderFit(RenderFit.TOP_LEFT)
        .backgroundColor(this.paper)
        .focusable(true).defaultFocus(true)
        .onTouch((e: TouchEvent) => {
          this.touch.event(e, () => this.redraw(), (kind: number) => { this.keyboard.show(kind); });
          if (e.type === TouchType.Up) { this.sample(); }
        })
      }.width('100%').height('100%').clip(true)
        .padding({ left: this.pad[0], top: this.pad[1], right: this.pad[2], bottom: this.pad[3] })
      if (this.failure) {
        Text(this.failure).padding(12).onClick(() => this.connect())
      }
    }.width('100%').height('100%').backgroundColor(this.paper)
    .onAreaChange((_old: Area, area: Area) => { this.area = area; this.relayout(); })
  }
}
