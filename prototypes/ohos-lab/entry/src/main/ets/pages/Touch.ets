import { pasteboard } from '@kit.BasicServicesKit';
import nativeChat from 'libpachat.so';

// Keep motion in logical units. Combine move events before each display frame.
// Slint owns hit-testing, selection handles, drag targets and scrolling bounds.
export class Touch {
  private originX: number = 0;
  private originY: number = 0;
  private x: number = 0;
  private y: number = 0;
  private mode: number = -1;
  private id: number = -1;
  private hold: number = -1;
  private last: number = 0;
  private velocity: number = 0;
  private fling: number = 0;
  private dx: number = 0;
  private dy: number = 0;

  cancel(): void {
    clearTimeout(this.hold);
    if (this.mode >= 3) { nativeChat.input(10, 0, 0); }
    this.mode = -1;
    this.id = -1;
    this.fling = this.velocity = this.dx = this.dy = 0;
  }

  frame(): boolean {
    if (this.fling !== 0) {
      const now = Date.now();
      const dt = Math.max(0, now - this.last);
      const decay = Math.exp(-dt / 230);
      this.dy += this.fling * 230 * (1 - decay);
      this.last = now;
      this.fling *= decay;
      if (Math.abs(this.fling) < 0.015) { this.fling = 0; }
    }
    if (this.dy !== 0) { nativeChat.input(1, 0, this.dy); this.dy = 0; }
    if (this.dx !== 0) { nativeChat.input(2, this.dx, this.originY); this.dx = 0; }
    return this.fling !== 0;
  }

  event(e: TouchEvent, redraw: () => void, edit: (kind: number) => void): void {
    if (e.type === TouchType.Cancel || (e.type === TouchType.Down && this.id >= 0)) { this.cancel(); redraw(); return; }
    if (e.changedTouches.length === 0) { return; }
    const pt = e.changedTouches[0];
    const now = Date.now();
    if (e.type === TouchType.Down && this.id < 0) {
      this.cancel();
      this.id = pt.id;
      this.originX = this.x = pt.x;
      this.originY = this.y = pt.y;
      this.last = now;
      this.mode = nativeChat.input(-1, pt.x, pt.y) === 1 ? 5 : 0;
      if (this.mode === 0) {
        this.hold = setTimeout(() => {
          this.mode = 4;
          nativeChat.input(3, this.originX, this.originY);
          redraw();
        }, 450);
      }
      return;
    }
    if (pt.id !== this.id) { return; }
    if (this.mode === 0 && Math.hypot(pt.x - this.originX, pt.y - this.originY) > 6) {
      clearTimeout(this.hold);
      this.mode = Math.abs(pt.x - this.originX) > Math.abs(pt.y - this.originY) ? 2 : 1;
    }
    if (this.mode >= 4) { nativeChat.input(this.mode, pt.x, pt.y); }
    if (this.mode === 1) {
      const delta = pt.y - this.y;
      this.dy += delta;
      if (now > this.last && delta !== 0) {
        this.velocity = 0.65 * delta / (now - this.last) + 0.35 * this.velocity;
      }
    }
    if (this.mode === 2) { this.dx += pt.x - this.x; }
    if (e.type === TouchType.Up) {
      clearTimeout(this.hold);
      if (this.mode === 0) {
        edit(nativeChat.input(0, pt.x, pt.y));
        const text = nativeChat.takeCopy();
        if (text.length > 0) {
          pasteboard.getSystemPasteboard().setData(pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text))
            .catch(() => { console.warn('PA clipboard unavailable'); });
        }
      }
      if (this.mode >= 4) { nativeChat.input(6, 0, 0); }
      if (this.mode === 1 && now - this.last < 80) { this.fling = this.velocity; }
      this.mode = -1;
      this.id = -1;
    }
    this.x = pt.x;
    this.y = pt.y;
    this.last = now;
    redraw();
  }
}
