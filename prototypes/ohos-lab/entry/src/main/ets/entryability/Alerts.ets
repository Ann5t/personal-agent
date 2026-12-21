import { pushService } from '@kit.PushKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { common, UIAbility, Want, wantAgent } from '@kit.AbilityKit';
import { preferences } from '@kit.ArkData';
import { util } from '@kit.ArkTS';
import { notificationManager } from '@kit.NotificationKit';
import nativeChat from 'libpachat.so';

interface Notice {
  event: string;
  profile?: string;
  target?: string;
  sequence?: string;
  kind?: string;
  messageId?: string;
  push?: boolean;
}

// The ability can keep receiving socket events when no frames are drawn.
// NotificationKit publishes locally. It cannot wake a terminated ability.
export class Alerts {
  private context: common.UIAbilityContext;
  private prefs: preferences.Preferences;
  private active: boolean = false;
  private ready: boolean = false;
  private connected: boolean = false;
  private profile: string = '';
  private listening: boolean = false;
  private pending: Promise<void> = Promise.resolve();
  private readonly card: number = 301;

  private ability: UIAbility;
  private push: boolean = false;
  private pushActive: boolean = false;
  // A reconnect is not an app launch. Keep this registration in RAM only,
  // reuse it on the next authenticated connection and listen for rotation.
  private currentToken: string = '';
  private watchToken: boolean = false;
  private generation: number = 0;
  private tokenChanged: (token: string) => void = (token: string): void => {
    if (this.pushActive && this.listening && token.length > 0) {
      this.generation++;
      this.register(token);
    }
  };

  constructor(context: common.UIAbilityContext, ability: UIAbility) {
    this.context = context;
    this.ability = ability;
    this.prefs = preferences.getPreferencesSync(context, { name: 'system_alerts_' + nativeChat.preview() });
    this.listening = nativeChat.watchAlerts((event: string) => {
      try { this.queue(JSON.parse(event) as Notice); }
      catch (_) { console.error('PA invalid notification event'); }
    }) === 1;
  }

  private register(token: string): void {
    // The pair-specific transport owns registration. No token in app preferences,
    // diagnostic output, the OS notification body or a conversation snapshot.
    this.currentToken = token;
    nativeChat.alertState(JSON.stringify({ event: 'register', profile: this.profile, enabled: token.length > 0, token: token }));
  }

  private stopPush(): void {
    this.generation++;
    this.pushActive = false;
    this.currentToken = '';
    if (this.watchToken) {
      try { pushService.off('tokenUpdate', this.tokenChanged); } catch (_) {}
      this.watchToken = false;
    }
  }

  private startPush(): void {
    if (!this.push || this.pushActive || !this.active || !this.ready || !this.connected || !this.listening) return;
    this.pushActive = true;
    const generation = ++this.generation;
    try {
      pushService.on('tokenUpdate', this.ability, this.tokenChanged);
      this.watchToken = true;
    } catch (_) { console.warn('PA push token listener unavailable'); }
    // Keep the local notification queue usable even if the provider is offline.
    this.fetchToken(generation);
  }

  private async fetchToken(generation: number): Promise<void> {
    try {
      const token = await pushService.getToken();
      if (generation !== this.generation || !this.listening || !this.pushActive) return;
      if (token.length > 0) this.register(token);
      else this.stopPush();
    } catch (error) {
      if (generation !== this.generation) return;
      this.stopPush();
      const code = (error as BusinessError).code;
      console.warn('PA push registration unavailable, code=' + code);
    }
  }

  stop(): void {
    this.stopPush();
    if (this.listening) nativeChat.stopAlerts();
    this.listening = false;
  }

  foreground(value: boolean): void {
    this.active = value;
    if (value) this.queue({ event: 'refresh' });
  }

  loaded(value: boolean): void {
    this.ready = value;
    if (value) this.queue({ event: 'refresh' });
  }

  private queue(msg: Notice): void {
    if (!this.listening) return;
    this.pending = this.pending.then(async () => {
      if (this.listening) await this.handle(msg);
    }).catch(() => {
      // Never acknowledge a failed system submission.
      if (this.listening) this.report(false);
      console.error('PA notification action failed');
    });
  }

  private get(key: string): string {
    try { return this.prefs.getSync(key, '') as string; }
    catch (_) { return ''; }
  }

  private cardProfile(): string {
    return this.get('profile');
  }

  private report(enabled: boolean): void {
    nativeChat.alertState(JSON.stringify({ event: 'state', enabled: enabled,
      profile: this.cardProfile(), sequence: this.get('sequence') }));
  }

  private async clear(): Promise<void> {
    if (!this.get('sequence')) return;
    try { await notificationManager.cancel(this.card); } catch (_) {
      // A user can already have dismissed the card.
    }
    try {
      this.prefs.deleteSync('nonce');
      this.prefs.deleteSync('profile');
      this.prefs.deleteSync('target');
      this.prefs.deleteSync('sequence');
      await this.prefs.flush();
    } catch (_) { console.error('PA could not forget local notification'); }
  }

  open(want: Want): void {
    if (!this.listening) return;
    const ticket = want.parameters?.['paTicket'];
    if (typeof ticket === 'string' && /^[0-9a-f]{32}$/.test(ticket)) {
      // Untrusted Want. Only our paired server can resolve this nonce and
      // checks that the message is still unread and addressed to this device.
      nativeChat.alertState(JSON.stringify({ event: 'push_open', ticket: ticket }));
      return;
    }
    const nonce = want.parameters?.['paNotice'];
    if (typeof nonce !== 'string' || !nonce || nonce !== this.get('nonce')) return;
    // On cold start the page has not yet bound the native app directory.
    const profile = this.cardProfile();
    if ((!this.profile || profile === this.profile) && nativeChat.bindApp(this.context.filesDir) === 1) {
      nativeChat.alertState(JSON.stringify({
        event: 'open', profile: profile, target: this.get('target'), sequence: this.get('sequence')
      }));
    }
    this.queue({ event: 'clear', profile: profile, sequence: this.get('sequence') });
  }

  private async handle(msg: Notice): Promise<void> {
    const profile = msg.profile || '';
    if ((msg.event === 'connected' || msg.event === 'attention') && !/^[0-9a-f]{32}$/.test(profile)) return;
    if (msg.event === 'clear') {
      if (profile === this.cardProfile() && (!msg.sequence || msg.sequence === this.get('sequence'))) await this.clear();
      return;
    }
    if (msg.event === 'revoked') {
      if (this.profile && profile !== this.profile) return;
      this.stopPush();
      this.connected = false;
      this.push = false;
      return;
    }
    if (msg.event === 'connected') {
      if (msg.push !== true || profile !== this.profile) this.stopPush();
      if (this.get('sequence') && profile !== this.cardProfile()) await this.clear();
      this.profile = profile;
      this.connected = true;
      this.push = msg.push === true;
    }
    if (msg.event === 'attention' && this.profile && profile !== this.profile) return;
    const manual = msg.event === 'toggle';
    try {
      const first = this.connected && this.active && this.ready && !this.prefs.hasSync('enabled');
      let enabled = this.prefs.getSync('enabled', false) === true;
      let allowed = await notificationManager.isNotificationEnabled();
      if ((manual || first) && this.ready && this.active) {
        enabled = !(manual && enabled && allowed);
        const asked = this.prefs.getSync('asked', false) === true;
        this.prefs.putSync('enabled', enabled);
        if (enabled && !allowed) this.prefs.putSync('asked', true);
        await this.prefs.flush();
        if (enabled && !allowed && this.listening && this.active && this.ready) {
          try {
            if (asked) {
              await notificationManager.openNotificationSettings(this.context);
            } else {
              await notificationManager.requestEnableNotification(this.context);
            }
          } catch (_) {
            // Rejection is a normal outcome. Returning from Settings also refreshes.
          }
          allowed = await notificationManager.isNotificationEnabled();
        }
      }
      if (!this.listening) return;
      if (!enabled || !allowed) {
        this.stopPush();
        if (this.push && this.connected) this.register('');
        this.report(false);
        await this.clear();
        return;
      }
    } catch (_) {
      if (this.listening) this.report(false);
      console.error('PA notification settings unavailable');
      return;
    }
    this.report(true);
    if (msg.event === 'connected' && this.push && this.currentToken) {
      this.register(this.currentToken);
    }
    this.startPush();
    if (msg.event !== 'attention' || !msg.sequence || !msg.target || this.active) return;
    if ((profile !== this.cardProfile() || msg.sequence !== this.get('sequence')) && !await this.publish(msg)) return;
    if (this.listening && profile === this.cardProfile() && msg.sequence === this.get('sequence')) {
      nativeChat.alertState(JSON.stringify({ event: 'received', profile: profile, sequence: msg.sequence }));
    }
  }

  private async publish(msg: Notice): Promise<boolean> {
    if (!msg.target || !msg.sequence) return false;
    try {
      const nonce = util.generateRandomUUID();
      const agent = await wantAgent.getWantAgent({
        wants: [{
          bundleName: this.context.abilityInfo.bundleName,
          abilityName: this.context.abilityInfo.name,
          parameters: { paNotice: nonce }
        }],
        operationType: wantAgent.OperationType.START_ABILITY,
        requestCode: this.card,
        wantAgentFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG]
      });
      if (!this.listening || this.active) return false;
      const title = msg.kind === 'discovery' ? '助手有新消息' :
        msg.kind === 'failed' ? '回复未完成' : msg.kind === 'complete' ? '回复已完成' : '有新消息';
      await notificationManager.publish({
        id: this.card,
        appMessageId: msg.messageId,
        // Owner-initiated work is a service result. An unsolicited finding
        // stays in the notification centre. Neither bypasses system choices.
        notificationSlotType: msg.kind === 'complete' || msg.kind === 'failed'
          ? notificationManager.SlotType.SERVICE_INFORMATION
          : notificationManager.SlotType.CONTENT_INFORMATION,
        wantAgent: agent,
        content: {
          notificationContentType: notificationManager.ContentType.NOTIFICATION_CONTENT_BASIC_TEXT,
          normal: { title: title, text: '点按返回对话' }
        }
      });
      this.prefs.putSync('profile', msg.profile || '');
      this.prefs.putSync('target', msg.target);
      this.prefs.putSync('sequence', msg.sequence);
      this.prefs.putSync('nonce', nonce);
      await this.prefs.flush();
      return true;
    } catch (_) {
      console.error('PA notification not delivered');
      return false;
    }
  }
}
