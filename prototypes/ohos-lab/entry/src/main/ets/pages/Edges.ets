import { window, display } from '@kit.ArkUI';
import nativeChat from 'libpachat.so';

// Raw measurements are in window-relative physical pixels. The same Rust
// resolver handles Android insets, pre-resized roots and display cutouts.
function measure(raw: number[], at: number, area: window.AvoidArea): void {
  raw[at] = Math.max(raw[at], area.leftRect.width);
  raw[at + 1] = Math.max(raw[at + 1], area.topRect.height);
  raw[at + 2] = Math.max(raw[at + 2], area.rightRect.width);
  raw[at + 3] = Math.max(raw[at + 3], area.bottomRect.height);
}

export class Edges {
  private stamp: number = 0;
  private holes: number[][] = [];
  public metrics: string = '';
  public imeVisible: boolean = false;
  private waterfall: number[] = [0, 0, 0, 0];
  private bounds: string = '';

  invalidate(): void { this.stamp++; this.bounds = ''; }

  read(win: window.Window, area: Area, scale: number, refresh: () => void, update: (pad: number[]) => void): void {
    const props = win.getWindowProperties();
    const rect = props.windowRect;
    const raw: number[] = new Array<number>(31).fill(0);
    raw[28] = rect.height;
    const cutout = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_CUTOUT);
    measure(raw, 0, win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM));
    measure(raw, 0, win.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR));
    // Window avoid rectangles describe the obstacle itself. A floating
    // notch has a nonzero distance to the edge. Android provides depths.
    const a = cutout.leftRect;
    const b = cutout.topRect;
    const c = cutout.rightRect;
    const d = cutout.bottomRect;
    raw[4] = a.width > 0 ? a.left + a.width : 0;
    raw[5] = b.height > 0 ? b.top + b.height : 0;
    raw[6] = c.width > 0 ? rect.width - c.left : 0;
    raw[7] = d.height > 0 ? rect.height - d.top : 0;
    // RESIZE already shrinks the root for the IME. A separate keyboard
    // inset may still refer to the previous orientation during rotation.
    // Never subtract the IME again from a pre-resized root.
    raw[16] = Math.round(Number(area.globalPosition.x) * scale);
    raw[17] = Math.round(Number(area.globalPosition.y) * scale);
    raw[18] = rect.width - raw[16] - Math.round(Number(area.width) * scale);
    raw[19] = rect.height - raw[17] - Math.round(Number(area.height) * scale);
    // Size and avoid-area callbacks have no ordering guarantee. Avoid
    // committing insets from a new window against the old root.
    if (Math.abs(Number(area.width) * scale - rect.width) > raw[0] + raw[2] + raw[4] + raw[6] + 1) { return; }
    raw[24] = a.top;
    raw[25] = c.top;
    raw[29] = a.top + a.height;
    raw[30] = c.top + c.height;
    raw[26] = Math.round(scale * 1000);
    raw[27] = rect.width > rect.height ? 2 : 1;
    const screen = display.getDisplayByIdSync(props.displayId);
    // During a rotation the display service may still expose the old
    // dimensions. Negative free space is never a physical obstruction.
    const right = Math.max(0, screen.width - rect.width - rect.left);
    const bottom = Math.max(0, screen.height - rect.height - rect.top);
    const key = [screen.id, screen.width, screen.height, screen.rotation].join('/');
    if (this.bounds !== key) {
      this.bounds = key;
      const stamp = ++this.stamp;
      this.holes = [];
      this.waterfall = [0, 0, 0, 0];
      screen.getCutoutInfo().then((info: display.CutoutInfo) => {
        if (stamp !== this.stamp) { return; }
        const w = info.waterfallDisplayAreaRects;
        this.waterfall = [w.left.width, w.top.height, w.right.width, w.bottom.height];
        this.holes = info.boundingRects.map((r: display.Rect) => [r.left, r.top, r.width, r.height]);
        refresh();
      }).catch(() => { /* Flat screens may not expose a waterfall. */ });
    }
    raw[8] = this.waterfall[0] - rect.left;
    raw[9] = this.waterfall[1] - rect.top;
    raw[10] = this.waterfall[2] - right;
    raw[11] = this.waterfall[3] - bottom;
    const corners: number[][] = [];
    try {
      const gaps = [Math.max(rect.left, rect.top), Math.max(right, rect.top),
        Math.max(right, bottom), Math.max(rect.left, bottom)];
      screen.getRoundedCorner().forEach((corner: display.RoundedCorner) => {
        raw[20 + corner.type] = Math.max(0, corner.radius - gaps[corner.type]);
        corners.push([corner.type, corner.position.x, corner.position.y, corner.radius]);
      });
    } catch (_) { /* Optional before API 23. */ }
    const pad = nativeChat.resolve(raw);
    const w = Math.round(Number(area.width) * scale);
    const h = Math.round(Number(area.height) * scale);
    if (pad[0] + pad[2] >= w || pad[1] + pad[3] >= h) { return; }
    const keyboard = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_KEYBOARD).bottomRect.height;
    this.imeVisible = keyboard > 0;
    if (nativeChat.diagnostics() === 1) { this.metrics = JSON.stringify({
      display: [screen.width, screen.height, screen.rotation],
      rect: [rect.left, rect.top, rect.width, rect.height],
      root: [raw[16], raw[17], w, h],
      scale: scale, corners: corners, holes: this.holes, waterfall: this.waterfall, raw: raw, pad: pad,
      keyboard: keyboard
    }); }
    update(pad);
  }
}
