package io.github.ann5t.personalagent;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

/**
 * The browser hands the result to a loopback listener in the app process.
 * A cached process can be frozen while the user is still in the browser.
 * This service shares that process, never the URL, code or account.
 */
public final class LoginReturnService extends Service {
    private static final String CHANNEL = "login_return";
    private static final int NOTICE = 402;
    // Stop before Android 14's short-service timeout, also on older Android.
    private static final int MAX_WAIT_MS = 150_000;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable expire = () -> finishWaiting();

    static boolean begin(Context context, Uri uri, String origin) {
        if (!"https".equals(uri.getScheme()) || !"auth.openai.com".equals(uri.getAuthority())
                || !"/api/accounts/authorize".equals(uri.getPath())
                || !(origin + "auth/callback").equals(uri.getQueryParameter("redirect_uri"))
                || !"code".equals(uri.getQueryParameter("response_type"))) return false;
        try {
            return context.startForegroundService(new Intent(context, LoginReturnService.class)) != null;
        } catch (RuntimeException unavailable) {
            // A manually resumed activity can still receive the callback.
            return false;
        }
    }

    @Override public void onCreate() {
        super.onCreate();
        try {
            NotificationManager manager = getSystemService(NotificationManager.class);
            manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, "登录返回", NotificationManager.IMPORTANCE_LOW));
            Intent back = new Intent(this, MainActivity.class).setAction(Intent.ACTION_VIEW)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
            PendingIntent resume = PendingIntent.getActivity(this, NOTICE, back,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            int icon = getResources().getIdentifier("inbox_notice", "drawable", getPackageName());
            Notification notice = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(icon == 0 ? android.R.drawable.ic_dialog_info : icon)
                .setContentTitle("正在等待 ChatGPT 授权")
                .setContentText("授权后点这里回到个人助手")
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setOnlyAlertOnce(true).setOngoing(true).setContentIntent(resume).build();
            startForeground(NOTICE, notice);
            handler.postDelayed(expire, MAX_WAIT_MS);
        } catch (RuntimeException unavailable) {
            stopSelf();
        }
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        return START_NOT_STICKY;
    }

    private void finishWaiting() {
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override public void onTimeout(int startId) { finishWaiting(); }
    @Override public void onTimeout(int startId, int fgsType) { finishWaiting(); }
    @Override public void onDestroy() {
        handler.removeCallbacks(expire);
        super.onDestroy();
    }
    @Override public IBinder onBind(Intent intent) { return null; }
}
