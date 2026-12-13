package io.github.ann5t.personalagent;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.security.MessageDigest;
import java.util.concurrent.Executor;
import java.util.function.Consumer;

/** Receive one matching, newer installer. No installation or unknown-source permissions. */
final class MobileUpdate {
    static final int SAVE = 105;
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
        if (workspace == null || !workspace.matches("[a-f0-9-]{36}") ||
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
                activity.runOnUiThread(() -> choose(ready, version));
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
            c.setReadTimeout(50000);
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

    private void choose(File file, String version) {
        pending = file;
        if (activity.isFinishing() || activity.isDestroyed() || !MainActivity.visible) {
            discard();
            finish("cancelled");
            return;
        }
        try {
            activity.startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType(MIME)
                .putExtra(Intent.EXTRA_TITLE, "personal-agent-" + version + "-android.apk"), SAVE);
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
        if (pending != null) pending.delete();
        pending = null;
    }
}
