package io.github.ann5t.personalagent;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.lang.ref.WeakReference;
import java.security.MessageDigest;
import java.util.concurrent.Executor;
import java.util.function.Consumer;

/** A one-package, user-confirmed update using the phone's system installer. */
final class MobileUpdate {
    static final int SAVE = 105;
    static final int ALLOW = 107;
    private static WeakReference<MobileUpdate> current = new WeakReference<>(null);
    private int session = -1;
    private String pendingVersion;
    private static final int LIMIT = 32 * 1024 * 1024;
    private static final String MIME = "application/vnd.android.package-archive";
    private static final String NUMBER = "(0|[1-9][0-9]{0,8})";
    private final Activity activity;
    private final Executor executor;
    private final Consumer<String> status;
    private boolean busy;
    private File pending;

    MobileUpdate(Activity activity, Executor executor, Consumer<String> status) {
        this.activity = activity;
        this.executor = executor;
        this.status = status;
    }

    private void finish(String message) {
        busy = false;
        if (!activity.isDestroyed() && !activity.isFinishing()) status.accept(message);
    }

    void fetch(String origin, String token, String workspace, String version, String digest, int size) {
        if (busy) {
            status.accept("busy");
            return;
        }
        if (workspace == null || !(workspace.equals("github") || workspace.matches("[a-f0-9-]{36}")) ||
                version == null || !version.matches(NUMBER + "[.]" + NUMBER + "[.]" + NUMBER) ||
                digest == null || !digest.matches("[a-f0-9]{64}") || size < 1 || size > LIMIT) {
            finish("invalid");
            return;
        }
        busy = true;
        status.accept("loading");
        executor.execute(() -> {
            File file = null;
            try {
                file = File.createTempFile("mobile-update-", ".apk", activity.getCacheDir());
                download(file, origin + "api/android-update/" + version + "/" + digest, token, workspace, size, digest);
                if (!matchesApplication(file, version)) throw new SecurityException();
                File ready = file;
                activity.runOnUiThread(() -> prepare(ready, version));
                file = null;
            } catch (SecurityException e) {
                activity.runOnUiThread(() -> finish("invalid"));
            } catch (Exception e) {
                activity.runOnUiThread(() -> finish("failed"));
            } finally {
                if (file != null) file.delete();
            }
        });
    }

    private static void download(File file, String url, String token, String workspace,
                                 int size, String digest) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection(Proxy.NO_PROXY);
        try {
            c.setRequestProperty("Authorization", "Bearer " + token);
            c.setRequestProperty("X-Workspace", workspace);
            c.setInstanceFollowRedirects(false);
            c.setConnectTimeout(3000);
            c.setReadTimeout(workspace.equals("github") ? 215000 : 50000);
            if (c.getResponseCode() != 200 || c.getContentLength() != size) throw new IOException();
            MessageDigest sha = MessageDigest.getInstance("SHA-256");
            try (InputStream in = c.getInputStream(); FileOutputStream out = new FileOutputStream(file)) {
                byte[] buffer = new byte[65536];
                int total = 0;
                for (int n; (n = in.read(buffer)) != -1;) {
                    total += n;
                    if (total > size) throw new IOException();
                    sha.update(buffer, 0, n);
                    out.write(buffer, 0, n);
                }
                if (total != size) throw new IOException();
            }
            byte[] actual = sha.digest();
            for (int i = 0; i < actual.length; i++) {
                if ((actual[i] & 255) != Integer.parseInt(digest.substring(2*i, 2*i+2), 16)) {
                    throw new SecurityException();
                }
            }
        } finally {
            c.disconnect();
        }
    }

    @SuppressWarnings("deprecation")
    private boolean matchesApplication(File file, String expected) throws PackageManager.NameNotFoundException {
        PackageManager pm = activity.getPackageManager();
        int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
        PackageInfo local = pm.getPackageInfo(activity.getPackageName(), flags);
        PackageInfo next = pm.getPackageArchiveInfo(file.getAbsolutePath(), flags);
        if (next == null || !local.packageName.equals(next.packageName) || !expected.equals(next.versionName)) return false;
        if (Build.VERSION.SDK_INT >= 28) {
            if (next.getLongVersionCode() <= local.getLongVersionCode()) return false;
        } else if (next.versionCode <= local.versionCode) return false;
        Signature[] from = certificates(local);
        Signature[] to = certificates(next);
        return from != null && to != null && from.length == 1 && to.length == 1 && from[0].equals(to[0]);
    }

    @SuppressWarnings("deprecation")
    private static Signature[] certificates(PackageInfo info) {
        if (Build.VERSION.SDK_INT < 28) return info.signatures;
        return info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners();
    }

    private void prepare(File file, String version) {
        pending = file;
        pendingVersion = version;
        if (activity.isFinishing() || activity.isDestroyed() || !MainActivity.visible) {
            cancel();
            return;
        }
        if (activity.getPackageManager().canRequestPackageInstalls()) {
            install();
            return;
        }
        status.accept("permission");
        new AlertDialog.Builder(activity)
                .setTitle("更新到 " + version)
                .setMessage("安装包已通过签名校验。请在系统设置中允许此应用安装更新，返回后还需确认安装。也可以只保存 APK。")
                .setPositiveButton("前往设置", (dialog, which) -> {
                    try {
                        activity.startActivityForResult(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            Uri.parse("package:" + activity.getPackageName())), ALLOW);
                    } catch (RuntimeException error) {
                        fallback();
                    }
                })
                .setNeutralButton("仅保存安装包", (dialog, which) -> choose())
                .setNegativeButton("取消", (dialog, which) -> cancel())
                .setOnCancelListener(dialog -> cancel()).show();
    }

    void afterSettings() {
        if (pending == null || activity.isFinishing() || activity.isDestroyed()) return;
        if (activity.getPackageManager().canRequestPackageInstalls()) install();
        else fallback();
    }

    private void install() {
        final File file = pending;
        if (file == null) return;
        status.accept("installing");
        executor.execute(() -> {
            PackageInstaller installer = activity.getPackageManager().getPackageInstaller();
            int id = -1;
            try {
                PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                    PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                params.setAppPackageName(activity.getPackageName());
                params.setSize(file.length());
                if (Build.VERSION.SDK_INT >= 31) {
                    params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
                }
                id = installer.createSession(params);
                try (PackageInstaller.Session job = installer.openSession(id);
                     InputStream source = new FileInputStream(file);
                     OutputStream target = job.openWrite("base.apk", 0, file.length())) {
                    byte[] buffer = new byte[65536];
                    for (int n; (n = source.read(buffer)) != -1;) target.write(buffer, 0, n);
                    job.fsync(target);
                }
                int prepared = id;
                activity.runOnUiThread(() -> commit(installer, prepared));
            } catch (Exception error) {
                abandon(installer, id);
                activity.runOnUiThread(this::fallback);
            }
        });
    }

    private static void abandon(PackageInstaller installer, int id) {
        if (id < 0) return;
        try { installer.abandonSession(id); } catch (RuntimeException ignored) { }
    }

    private void commit(PackageInstaller installer, int id) {
        if (pending == null || !MainActivity.visible || activity.isFinishing() || activity.isDestroyed()) {
            abandon(installer, id);
            cancel();
            return;
        }
        session = id;
        current = new WeakReference<>(this);
        try (PackageInstaller.Session job = installer.openSession(id)) {
            // The system populates EXTRA_STATUS. Only our private, explicit receiver
            // can receive the result, and the session ID is checked separately.
            Intent result = new Intent(activity, InstallResult.class);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= 31) flags |= PendingIntent.FLAG_MUTABLE;
            job.commit(PendingIntent.getBroadcast(activity, id, result, flags).getIntentSender());
        } catch (Exception error) {
            abandon(installer, id);
            session = -1;
            fallback();
        }
    }

    @SuppressWarnings("deprecation")
    static void receive(Intent result) {
        MobileUpdate update = current.get();
        if (update == null || update.session < 0 || update.pending == null ||
                result.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) != update.session) return;
        int outcome = result.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (outcome == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent prompt = result.getParcelableExtra(Intent.EXTRA_INTENT);
            if (prompt != null && MainActivity.visible && !update.activity.isDestroyed()) {
                try {
                    update.activity.startActivity(prompt);
                    return;
                } catch (RuntimeException ignored) { }
            }
            abandon(update.activity.getPackageManager().getPackageInstaller(), update.session);
            update.session = -1;
            update.fallback();
            return;
        }
        update.session = -1;
        if (outcome == PackageInstaller.STATUS_SUCCESS) {
            update.discard();
            update.finish("updated");
        } else if (outcome == PackageInstaller.STATUS_FAILURE_ABORTED) {
            update.cancel();
        } else {
            update.fallback();
        }
    }

    private void cancel() {
        discard();
        finish("cancelled");
    }

    private void fallback() {
        if (pending == null || activity.isDestroyed() || activity.isFinishing()) {
            cancel();
            return;
        }
        new AlertDialog.Builder(activity)
            .setTitle("未能直接安装")
            .setMessage("可以将已校验的安装包保存到手机，稍后点开更新。")
            .setPositiveButton("保存安装包", (dialog, which) -> choose())
            .setNegativeButton("取消", (dialog, which) -> cancel())
            .setOnCancelListener(dialog -> cancel()).show();
    }

    private void choose() {
        status.accept("saving");
        try {
            activity.startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType(MIME)
                .putExtra(Intent.EXTRA_TITLE, "personal-agent-" + pendingVersion + "-android.apk"), SAVE);
        } catch (RuntimeException e) {
            discard();
            finish("write_error");
        }
    }

    void save(Uri destination) {
        File file = pending;
        pending = null;
        if (file == null) return;
        if (destination == null) {
            file.delete();
            finish("cancelled");
            return;
        }
        executor.execute(() -> {
            try {
                try (InputStream source = new FileInputStream(file);
                     OutputStream out = activity.getContentResolver().openOutputStream(destination, "w")) {
                    if (out == null) throw new IOException();
                    byte[] buffer = new byte[65536];
                    for (int n; (n = source.read(buffer)) != -1;) out.write(buffer, 0, n);
                }
                activity.runOnUiThread(() -> finish("saved"));
            } catch (Exception e) {
                activity.runOnUiThread(() -> finish("write_error"));
            } finally {
                file.delete();
            }
        });
    }

    void discard() {
        if (current.get() == this) current.clear();
        if (session >= 0) {
            abandon(activity.getPackageManager().getPackageInstaller(), session);
            session = -1;
        }
        if (pending != null) pending.delete();
        pending = null;
    }
}
