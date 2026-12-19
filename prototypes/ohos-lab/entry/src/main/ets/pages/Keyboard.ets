import inputMethod from '@ohos.inputMethod';
import nativeChat from 'libpachat.so';

// The editable control and its contents belong to Slint. ArkUI only forwards
// committed input and platform keyboard lifecycle events.
export class Keyboard {
  private ime = inputMethod.getController();
  private wanted: number = 0;
  private attached: number = 0;
  private readonly code: number = 2;
  private readonly address: number = 3;
  private readonly location: number = 4;
  private busy: boolean = false;
  private changed: () => void;

  constructor(changed: () => void) { this.changed = changed; }

  private listen(): void {
    this.ime.on('insertText', (s: string) => { nativeChat.text(s); this.changed(); });
    this.ime.on('deleteLeft', (length: number) => {
      for (let i = 0; i < length; i++) { nativeChat.text('\b'); }
      this.changed();
    });
    this.ime.on('sendFunctionKey', () => {
      nativeChat.text('\n');
      if (this.attached === this.address) { this.show(this.code); }
      this.changed();
    });
  }

  close(): void { this.show(0); }

  private unlisten(): void {
    this.ime.off('insertText');
    this.ime.off('deleteLeft');
    this.ime.off('sendFunctionKey');
  }

  async show(kind: number): Promise<void> {
    this.wanted = Math.max(0, kind);
    if (this.busy) { return; }
    this.busy = true;
    const next = this.wanted;
    try {
      if (this.attached && this.attached !== next) {
        this.unlisten();
        await this.ime.detach();
        this.attached = 0;
      }
      if (next && this.attached === next) {
        await this.ime.showTextInput();
      } else if (next && this.wanted === next) {
        const mode = inputMethod.TextInputType;
        const enter = inputMethod.EnterKeyType;
        await this.ime.attach(true, { inputAttribute: {
          textInputType: next === this.code ? mode.NUMBER_PASSWORD : next === this.address ? mode.URL : next === this.location ? mode.NUMBER : mode.MULTILINE,
          enterKeyType: (next === this.code || next === this.location) ? enter.DONE : next === this.address ? enter.NEXT : enter.NEWLINE
        }});
        this.attached = next;
        this.listen();
      }
    } catch (_) {
      this.attached = 0;
      console.warn('PA keyboard request failed');
    } finally {
      this.busy = false;
      if (this.wanted !== next) { this.show(this.wanted); }
    }
  }
}
