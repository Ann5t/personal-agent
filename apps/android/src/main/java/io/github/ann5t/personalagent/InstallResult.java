package io.github.ann5t.personalagent;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Explicit, unexported PendingIntent target for our own package update. */
public final class InstallResult extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent result) {
        MobileUpdate.receive(result);
    }
}
