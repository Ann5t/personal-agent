import { Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { Alerts } from './Alerts';

export default class EntryAbility extends UIAbility {
  private alerts?: Alerts;

  onConfigurationUpdate(config: Configuration): void {
    const mode = config.colorMode;
    if (mode === ConfigurationConstant.ColorMode.COLOR_MODE_LIGHT ||
      mode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK) {
      AppStorage.setOrCreate('hostDark', mode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK);
    }
  }

  onCreate(want: Want): void {
    this.onConfigurationUpdate(this.context.config);
    try {
      this.alerts = new Alerts(this.context, this);
      this.alerts.open(want);
    } catch (_) {
      console.error('PA notification host unavailable');
    }
  }

  onNewWant(want: Want): void { this.alerts?.open(want); }
  onForeground(): void { this.alerts?.foreground(true); }
  onBackground(): void { this.alerts?.foreground(false); }
  onDestroy(): void { this.alerts?.stop(); }
  onWindowStageDestroy(): void { this.alerts?.loaded(false); }

  onWindowStageCreate(stage: window.WindowStage): void {
    stage.loadContent('pages/Index').then(() => {
      this.alerts?.loaded(true);
    }).catch(() => { console.error('PA launch failed'); });
  }
}
