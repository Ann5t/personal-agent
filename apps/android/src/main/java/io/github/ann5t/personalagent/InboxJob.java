package io.github.ann5t.personalagent;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;

/** User-initiated, OS scheduled checks. The system notification contains
 * neither project information nor message text, even on unlocked devices. */
public final class InboxJob extends JobService {
    static final String OPEN = "io.github.ann5t.personalagent.OPEN_INBOX";
    private static final int JOB = 401;
    private static final String CHANNEL = "assistant";
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();
    private final Handler main = new Handler(Looper.getMainLooper());
    private Future<?> worker;
    private JobParameters active;

    private static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("notification-preferences", MODE_PRIVATE);
    }

    private static boolean permitted(Context c) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        NotificationChannel channel = nm.getNotificationChannel(CHANNEL);
        return nm.areNotificationsEnabled() &&
            (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    static boolean enabled(Context c) {
        return prefs(c).getBoolean("enabled", false) && permitted(c);
    }

    static void resume(Context c) {
        if (enabled(c) && c.getSystemService(JobScheduler.class).getPendingJob(JOB) == null)
            set(c, true);
    }

    static boolean set(Context c, boolean enable) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        JobScheduler jobs = c.getSystemService(JobScheduler.class);
        if (enable) nm.createNotificationChannel(
            new NotificationChannel(CHANNEL, "助手新消息", NotificationManager.IMPORTANCE_DEFAULT));
        boolean ok = enable && permitted(c);
        if (ok) {
            JobInfo job = new JobInfo.Builder(JOB, new ComponentName(c, InboxJob.class))
                .setPeriodic(15 * 60 * 1000L).build();
            try {
                ok = jobs.schedule(job) == JobScheduler.RESULT_SUCCESS;
            } catch (IllegalStateException | SecurityException denied) {
                ok = false;
            }
        }
        if (!ok) {
            jobs.cancel(JOB);
            nm.cancel(JOB);
        }
        prefs(c).edit().putBoolean("enabled", ok).apply();
        return ok;
    }

    @Override public boolean onStartJob(JobParameters params) {
        if (!enabled(this) || MainActivity.visible) return false;
        active = params;
        worker = IO.submit(() -> {
            String result = null;
            try {
                String local = MainActivity.startFor(this);
                JSONObject selected = request(local, "api/devices", "current", "").optJSONObject("active");
                if (selected != null) {
                    result = request(local, "api", "inbox_signal", selected.getString("id")).optString("latest", "");
                }
            } catch (Exception | LinkageError unavailable) {
                // Offline, older service, or unable to unlock: leave the inbox on the hub.
            }
            final String latest = result;
            main.post(() -> {
                if (active != params) return;
                try {
                    if (!MainActivity.visible && latest != null && enabled(this)) show(latest);
                } catch (SecurityException disabled) {
                    set(this, false);
                } finally {
                    active = null;
                    jobFinished(params, false);
                }
            });
        });
        return true;
    }

    @Override public boolean onStopJob(JobParameters params) {
        if (active == params) {
            active = null;
            if (worker != null) worker.cancel(true);
        }
        return false;
    }

    private JSONObject request(String local, String path, String op, String scope) throws Exception {
        int sep = local.indexOf('#');
        String origin = local.substring(0, sep);
        if (!origin.matches("http://127\\.0\\.0\\.1:[0-9]+/")) throw new IllegalStateException();
        HttpURLConnection con = (HttpURLConnection)new URL(origin + path).openConnection(Proxy.NO_PROXY);
        try {
            con.setConnectTimeout(4000);
            con.setReadTimeout(18000);
            con.setInstanceFollowRedirects(false);
            con.setRequestMethod("POST");
            con.setRequestProperty("Authorization", "Bearer " + local.substring(sep + 1));
            con.setRequestProperty("Content-Type", "application/json");
            con.setRequestProperty("x-workspace", scope);
            con.setDoOutput(true);
            try (OutputStream out = con.getOutputStream()) {
                out.write(new JSONObject().put("op", op).toString().getBytes(StandardCharsets.UTF_8));
            }
            if (con.getResponseCode() != 200) throw new IllegalStateException();
            try (InputStream in = con.getInputStream()) {
                byte[] buffer = new byte[2048];
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                for (int n; (n = in.read(buffer)) != -1;) {
                    if (bytes.size() + n > 8192) throw new IllegalStateException();
                    bytes.write(buffer, 0, n);
                }
                return new JSONObject(bytes.toString("UTF-8"));
            }
        } finally {
            con.disconnect();
        }
    }

    private void show(String id) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (!id.matches("[0-9a-f-]{36}")) { nm.cancel(JOB); return; }
        SharedPreferences store = prefs(this);
        String seen = store.getString("delivered", "");
        if (seen.contains(id)) return;
        Intent open = new Intent(this, MainActivity.class).setAction(OPEN).putExtra("notice", id)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent tap = PendingIntent.getActivity(this, JOB, open,
            PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        int icon = getResources().getIdentifier("inbox_notice", "drawable", getPackageName());
        if (icon == 0) icon = android.R.drawable.ic_dialog_info;
        Notification content = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(icon).setContentTitle("个人助手").setContentText("有新线索，点按查看")
            .setVisibility(Notification.VISIBILITY_PRIVATE).setAutoCancel(true).setContentIntent(tap).build();
        nm.notify(JOB, content);
        String updated = id + "," + seen;
        store.edit().putString("delivered", updated.substring(0, Math.min(37 * 120, updated.length()))).apply();
    }
}
