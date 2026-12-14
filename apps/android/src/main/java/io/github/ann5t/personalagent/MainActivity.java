package io.github.ann5t.personalagent;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.MediaStore;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;
import android.window.OnBackInvokedDispatcher;


import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    private static final int ATTACH = 101, CAMERA = 102, SAVE = 103;
    private static final int QR_PERMISSION = 105, PHOTO_PERMISSION = 106;
    private volatile boolean scannerVisible;
    private PermissionRequest scanRequest;
    private final MobileSpeech speech = new MobileSpeech(this, this::speechResult);

    private void speechResult(String id, String status, String value) {
        if (loaded) emit("speechResult", new org.json.JSONArray()
            .put(id).put(status).put(value).toString());
    }
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();
    private static native String startLocal(String directory, byte[] secret);
    private FrameLayout root;
    private TextView splash;
    private boolean failureShown;
    private WebView web;
    private String origin;
    private String session;
    private ValueCallback<Uri[]> choice;
    private Uri capture;
    private String exportPath;
    private String exportOwner;
    private final MobileUpdate update = new MobileUpdate(this, IO, state -> {
        emit("installationStatus", org.json.JSONObject.quote(state));
    });
    private boolean loaded;
    private boolean waitingForLogin;
    private String pendingNotice;
    private MobileShare incoming;
    private static final int NOTIFICATIONS = 104;
    static volatile boolean visible;

    // The Activity and the system job share one application process and one
    // keystore envelope, including on a cold start from the background.
    static synchronized String startFor(Context context) throws Exception {
        IsolatedRunner.context = context.getApplicationContext();
        System.loadLibrary("agent_hub");
        File directory = context.getNoBackupFilesDir();
        byte[] secret = LocalKey.load(directory);
        try {
            return startLocal(directory.getAbsolutePath(), secret);
        } finally {
            Arrays.fill(secret, (byte) 0);
        }
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (state == null) receive(getIntent());
        InboxJob.resume(this);
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.WHITE);
        setContentView(root);
        getWindow().setNavigationBarColor(Color.WHITE);
        getWindow().getDecorView().setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
        if (Build.VERSION.SDK_INT >= 29) getWindow().setNavigationBarContrastEnforced(false);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            root.setOnApplyWindowInsetsListener((v, insets) -> {
                Insets size = insets.getInsets(WindowInsets.Type.systemBars() |
                    WindowInsets.Type.ime() | WindowInsets.Type.displayCutout());
                v.setPadding(size.left, size.top, size.right, size.bottom);
                return WindowInsets.CONSUMED;
            });
            WindowInsetsController controller = getWindow().getInsetsController();
            int appearance = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS |
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
            if (controller != null) controller.setSystemBarsAppearance(appearance, appearance);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::back);
        }
        splash = new TextView(this);
        splash.setBackgroundColor(Color.WHITE);
        splash.setClickable(true);
        splash.setText("个人助手");
        splash.setTextSize(20);
        splash.setTextColor(Color.rgb(9,107,94));
        splash.setGravity(android.view.Gravity.CENTER);
        root.addView(splash);
        IO.execute(() -> {
            try {
                String local = startFor(this);
                runOnUiThread(() -> showClient(local));
                CaptureProvider.prune(this);
            } catch (Exception | LinkageError failure) {
                runOnUiThread(() -> failure("无法打开本机数据。请检查存储空间和应用版本。不要清除应用数据。"));
            }
        });
    }

    private boolean alive() { return !isFinishing() && !isDestroyed(); }

    // These snippets run outside the JS bundler. Only fixed, app-owned
    // callbacks and JSON-encoded arguments are passed to the WebView.
    private void emit(String callback, String value) {
        if (alive() && web != null) {
            web.evaluateJavascript("window." + callback + " && window." + callback + "(" + value + ")", null);
        }
    }

    private void failure(String reason) {
        if (!alive() || failureShown) return;
        failureShown = true;
        new AlertDialog.Builder(this).setTitle("个人助手暂时无法启动")
            .setMessage(reason)
            .setCancelable(false)
            .setPositiveButton("重试", (dialog, which) -> recreate())
            .setNegativeButton("关闭", (dialog, which) -> finish()).show();
    }

    private void renderFailure() {
        android.content.pm.PackageInfo engine = WebView.getCurrentWebViewPackage();
        String version = engine == null ? "" : "（WebView " + engine.versionName + "）";
        failure("界面加载失败" + version + "。请先重试。若仍无法打开，请更新个人助手或系统 WebView，无需清除数据。");
    }

    private void showClient(String local) {
        if (!alive()) return;
        origin = local.substring(0, local.indexOf('#'));
        session = local.substring(local.indexOf('#') + 1);
        try {
            web = new WebView(this);
        } catch (RuntimeException failure) {
            failure("请在系统中安装或启用 Android System WebView，然后重试。");
            return;
        }
        WebView.setWebContentsDebuggingEnabled((getApplicationInfo().flags &
            android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0);
        WebSettings settings = web.getSettings();
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setCacheMode(WebSettings.LOAD_NO_CACHE);
        settings.setSaveFormData(false);
        settings.setGeolocationEnabled(false);
        web.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        web.setWebViewClient(new WebViewClient() {
            @Override public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest request) {
                Uri uri = request.getUrl();
                if (uri.toString().startsWith(origin)) return false;
                if (request.isForMainFrame() && request.hasGesture() &&
                    ("https".equals(uri.getScheme()) || "http".equals(uri.getScheme()))) {
                    waitingForLogin = LoginReturnService.begin(MainActivity.this, uri, origin);
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE));
                    } catch (RuntimeException ignored) {
                        endLoginWait();
                        toast("请先安装浏览器。");
                    }
                }
                return true;
            }
            @Override public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest request) {
                String url = request.getUrl().toString();
                if (url.startsWith(origin) || url.startsWith("blob:" + origin) || url.startsWith("data:image/")) return null;
                return new WebResourceResponse("text/plain", "UTF-8", new ByteArrayInputStream(new byte[0]));
            }
            @Override public void onReceivedError(WebView v, WebResourceRequest r, WebResourceError e) {
                if (r.isForMainFrame()) failure("未能连接本机服务。请重新打开应用。");
            }
            @Override public void onPageFinished(WebView v, String url) {
                if (!alive() || url == null || !url.startsWith(origin)) return;
                // A module parse error can leave a successful HTTP 200 with an
                // empty root. Check after deferred module execution, not at DOM creation.
                v.evaluateJavascript("!!document.querySelector('#root[data-started]')",
                    result -> { if (alive() && web == v && "false".equals(result)) renderFailure(); });
            }
            @Override public boolean onRenderProcessGone(WebView v, android.webkit.RenderProcessGoneDetail detail) {
                if (web == v) {
                    root.removeView(v);
                    web = null;
                    loaded = false;
                    v.destroy();
                    renderFailure();
                }
                return true;
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            @Override public boolean onShowFileChooser(WebView v, ValueCallback<Uri[]> cb, FileChooserParams params) {
                if (v.getUrl() == null || !v.getUrl().startsWith(origin)) return false;
                choose(cb, params);
                return true;
            }
            @Override public void onPermissionRequest(PermissionRequest request) {
                if (!canScan(request) || scanRequest != null) { request.deny(); return; }
                if (cameraAllowed()) {
                    request.grant(new String[] { PermissionRequest.RESOURCE_VIDEO_CAPTURE });
                } else {
                    scanRequest = request;
                    requestPermissions(new String[] {android.Manifest.permission.CAMERA}, QR_PERMISSION);
                }
            }
            @Override public void onPermissionRequestCanceled(PermissionRequest request) {
                if (scanRequest == request) scanRequest = null;
            }
        });
        web.addJavascriptInterface(new Bridge(), "PersonalAgent");
        root.addView(web, 0);
        root.requestApplyInsets();
        web.loadUrl(local);
        root.postDelayed(() -> {
            if (!loaded && alive()) failure("启动等待超时。请检查与主设备的连接后重试，无需清除数据。");
        }, 25000);
    }

    @Override protected void onStart() { super.onStart(); visible = true; }

    @Override protected void onResume() {
        super.onResume();
        endLoginWait();
    }

    private void endLoginWait() {
        if (!waitingForLogin) return;
        waitingForLogin = false;
        stopService(new Intent(this, LoginReturnService.class));
    }

    @Override protected void onStop() {
        visible = false;
        scannerVisible = false;
        speech.stop();
        super.onStop();
    }

    private boolean cameraAllowed() {
        return checkSelfPermission(android.Manifest.permission.CAMERA)
            == android.content.pm.PackageManager.PERMISSION_GRANTED;
    }

    private boolean canScan(PermissionRequest request) {
        if (!visible || !loaded || !scannerVisible || !alive() || web.getUrl() == null
                || !web.getUrl().startsWith(origin)) return false;
        Uri site = request.getOrigin();
        String[] resources = request.getResources();
        return resources.length == 1 && PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(resources[0])
            && "http".equals(site.getScheme()) && "127.0.0.1".equals(site.getHost())
            && site.getPort() == Uri.parse(origin).getPort();
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        receive(intent);
    }

    private void receive(Intent intent) {
        // The browser return link only brings the activity to the foreground.
        // Credentials can only be received on the loopback server.
        if (intent != null && Intent.ACTION_VIEW.equals(intent.getAction())) return;
        if (!MobileShare.handles(intent)) {
            readNotice(intent);
            return;
        }
        if (incoming != null) {
            toast("请先处理上一份分享，再重新分享。");
            return;
        }
        try {
            incoming = MobileShare.read(this, intent);
            deliverShare();
        } catch (SecurityException denied) {
            toast("无法读取分享的文件，请从原应用重新分享。");
        } catch (RuntimeException malformed) {
            toast("未能接收分享。一次最多 12 个附件或两万字。");
        }
    }

    private void deliverShare() {
        if (incoming != null && loaded && alive())
            emit("receiveShare", incoming.preview());
    }

    private void readNotice(Intent intent) {
        if (intent == null || !InboxJob.OPEN.equals(intent.getAction())) return;
        String id = intent.getStringExtra("notice");
        if (id == null || !id.matches("[0-9a-f-]{36}")) return;
        pendingNotice = id;
        deliverNotice();
    }

    private void deliverNotice() {
        if (pendingNotice != null && loaded && alive()) {
            emit("receiveInbox", org.json.JSONObject.quote(pendingNotice));
            pendingNotice = null;
        }
    }

    private void watchInbox(boolean enable) {
        if (!alive()) return;
        if (enable && Build.VERSION.SDK_INT >= 33 &&
                checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS}, NOTIFICATIONS);
            return;
        }
        boolean enabled = InboxJob.set(this, enable);
        if (enable) emit("notificationStatus", Boolean.toString(enabled));
    }

    @Override public void onRequestPermissionsResult(int code, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(code, permissions, results);
        if (code == QR_PERMISSION && scanRequest != null) {
            PermissionRequest request = scanRequest;
            scanRequest = null;
            if (cameraAllowed() && canScan(request)) {
                request.grant(new String[] { PermissionRequest.RESOURCE_VIDEO_CAPTURE });
            } else request.deny();
        }
        if (code == PHOTO_PERMISSION && choice != null && alive()) {
            if (cameraAllowed()) openCamera();
            else { finishChoice(null); toast("未授权拍照，仍可选择已有图片。"); }
        }
        if (code == NOTIFICATIONS && alive()) {
            boolean allowed = results.length != 0 && results[0] == android.content.pm.PackageManager.PERMISSION_GRANTED;
            boolean enabled = InboxJob.set(this, allowed);
            emit("notificationStatus", Boolean.toString(enabled));
        }
    }

    private final class Bridge {
        @JavascriptInterface public boolean hasRecognition() { return speech.hasRecognition(); }
        @JavascriptInterface public boolean hasReader() { return speech.hasReader(); }
        @JavascriptInterface public void dictate(String id) {
            if (id == null || !id.matches("[a-z0-9-]{1,64}")) return;
            runOnUiThread(() -> {
                if (alive() && visible && loaded) speech.dictate(id);
            });
        }
        @JavascriptInterface public void readAloud(String id, String text, String language) {
            if (id == null || !id.matches("[a-z0-9-]{1,64}")) return;
            runOnUiThread(() -> {
                if (alive() && visible && loaded) speech.read(id, text, language);
            });
        }
        @JavascriptInterface public void stopReading() { runOnUiThread(speech::stop); }

        @JavascriptInterface public void scanning(boolean enabled) { scannerVisible = enabled; }
        @JavascriptInterface public boolean watching() { return InboxJob.enabled(MainActivity.this); }
        @JavascriptInterface public void watch(boolean allow) { runOnUiThread(() -> watchInbox(allow)); }

        @JavascriptInterface public void ready() {
            runOnUiThread(() -> {
                if (!alive() || web == null) return;
                loaded = true;
                if (splash != null) {
                    root.removeView(splash);
                    splash = null;
                }
                deliverNotice();
                deliverShare();
            });
        }

        @JavascriptInterface public void renderFailed() { runOnUiThread(MainActivity.this::renderFailure); }

        @JavascriptInterface public void finishShare(String id) {
            runOnUiThread(() -> {
                if (incoming != null && incoming.id.equals(id)) incoming = null;
            });
        }

        @JavascriptInterface public void androidUpdate(String owner, String version, String digest, int size) {
            runOnUiThread(() -> {
                if (alive() && visible && loaded) update.fetch(origin, session, owner, version, digest, size);
            });
        }

        @JavascriptInterface public void save(String id, int version, String name, String type, String owner) {
            if (owner == null || !owner.matches("[a-f0-9-]{36}")) return;
            if (id == null || !id.matches("[a-f0-9-]{36}") || version < 1 || name == null ||
                name.contains("/") || name.contains("\\") || name.length() > 512) return;
            pickDestination("api/download/" + id + "/" + version, name, type, owner);
        }

        @JavascriptInterface public void saveTranscript(String id, String format, String name, String owner) {
            if (owner == null || !owner.matches("[a-f0-9-]{36}") ||
                id == null || !id.matches("[a-f0-9-]{36}") ||
                !("md".equals(format) || "zip".equals(format) || "materials".equals(format)) ||
                name == null || name.contains("/") || name.contains("\\") ||
                name.length() > 512 || !name.endsWith("md".equals(format) ? ".md" : ".zip")) return;
            pickDestination("api/export/" + id + "/" + format, name,
                "md".equals(format) ? "text/markdown" : "application/zip", owner);
        }

        @JavascriptInterface public void saveBackup(String id, String name) {
            if (id == null || !id.matches("[a-f0-9-]{36}") || name == null ||
                !name.matches("个人助手-[0-9]{8}-[0-9]{6}[.]pabackup")) return;
            pickDestination("api/backup/" + id + "/file", name, "application/octet-stream", "");
        }

        private void pickDestination(String path, String name, String type, String owner) {
            runOnUiThread(() -> {
                if (!alive()) return;
                if (exportPath != null) {
                    toast("请先完成上一次保存。");
                    return;
                }
                exportPath = path;
                exportOwner = owner;
                try {
                    startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                        .setType(type == null ? "application/octet-stream" : type)
                        .putExtra(Intent.EXTRA_TITLE, name)
                        .addCategory(Intent.CATEGORY_OPENABLE), SAVE);
                } catch (RuntimeException e) {
                    exportPath = null;
                    toast("无法打开系统文件选择器。");
                }
            });
        }
    }

    private void openCamera() {
        try {
            capture = CaptureProvider.create(this);
            Intent request = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
            request.putExtra(MediaStore.EXTRA_OUTPUT, capture);
            request.setClipData(ClipData.newRawUri("photo", capture));
            request.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
            startActivityForResult(request, CAMERA);
        } catch (Exception failure) {
            finishChoice(null);
            toast("无法打开相机，请从相册选择。");
        }
    }

    private void choose(ValueCallback<Uri[]> cb, WebChromeClient.FileChooserParams params) {
        // Reuse the normal attachment pipeline without giving JavaScript URI access.
        for (String type : params.getAcceptTypes()) {
            if (type == null || !type.startsWith(MobileShare.MIME_PREFIX)) continue;
            Uri[] files = null;
            try {
                if (incoming != null) files = incoming.accepted(this, type);
            } catch (RuntimeException denied) {
                // The source may have revoked its temporary read grant.
            }
            cb.onReceiveValue(files);
            if (files == null) toast("文件已不可用，请重新分享。");
            return;
        }
        finishChoice(null);
        choice = cb;
        try {
            if (params.isCaptureEnabled()) {
                if (cameraAllowed()) openCamera();
                else requestPermissions(new String[] {android.Manifest.permission.CAMERA}, PHOTO_PERMISSION);
            } else {
                boolean photos = Arrays.asList(params.getAcceptTypes()).contains("image/*");
                boolean multiple = params.getMode() == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE;
                Intent intent;
                if (photos && Build.VERSION.SDK_INT >= 33) {
                    intent = new Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*");
                    if (multiple) intent.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MediaStore.getPickImagesMaxLimit());
                } else {
                    intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                        .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple).setType(photos ? "image/*" : "*/*");
                }
                startActivityForResult(intent, ATTACH);
            }
        } catch (Exception e) {
            finishChoice(null);
            toast("无法打开相机或文件选择器，请改用文件。");
        }
    }

    private void finishChoice(Uri[] uris) {
        if (choice != null) choice.onReceiveValue(uris);
        choice = null;
        if (capture != null) {
            revokeUriPermission(capture, Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            if (uris == null) CaptureProvider.resolve(this, capture).delete();
            capture = null;
        }
    }

    private boolean externalDocument(Uri uri) {
        return uri != null && "content".equals(uri.getScheme()) &&
            !CaptureProvider.AUTHORITY.equals(uri.getAuthority()) && uri.getAuthority() != null;
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == MobileSpeech.REQUEST) {
            speech.receive(result, data);
            return;
        }
        if (code == MobileUpdate.ALLOW) {
            update.afterSettings();
            return;
        }
        if (code == MobileUpdate.SAVE) {
            update.save(result == RESULT_OK && data != null && externalDocument(data.getData()) ? data.getData() : null);
            return;
        }
        if (code == SAVE) {
            String path = exportPath;
            String owner = exportOwner;
            exportOwner = null;
            exportPath = null;
            if (path != null && result == RESULT_OK && data != null && externalDocument(data.getData())) {
                Uri destination = data.getData();
                IO.execute(() -> export(path, destination, owner));
            } else if (path != null && path.startsWith("api/backup/")) {
                toast(result == RESULT_CANCELED ? "已取消保存" : "未选中可保存的位置。");
            }
            return;
        }
        if (choice == null) return;
        List<Uri> files = new ArrayList<>();
        if (result == RESULT_OK && code == CAMERA && capture != null) {
            if (CaptureProvider.resolve(this, capture).length() > 0) files.add(capture);
        } else if (result == RESULT_OK && code == ATTACH && data != null) {
            ClipData clip = data.getClipData();
            if (clip == null) {
                if (externalDocument(data.getData())) files.add(data.getData());
            } else {
                for (int i = 0; i < clip.getItemCount(); i++) {
                    Uri item = clip.getItemAt(i).getUri();
                    if (externalDocument(item)) files.add(item);
                }
            }
        }
        finishChoice(files.isEmpty() ? null : files.toArray(new Uri[0]));
    }

    private void export(String path, Uri destination, String owner) {
        HttpURLConnection connection = null;
        try {
            connection = (HttpURLConnection) new URL(origin + path).openConnection(Proxy.NO_PROXY);
            connection.setRequestProperty("Authorization", "Bearer " + session);
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(3000);
            if (owner != null && !owner.isEmpty()) connection.setRequestProperty("X-Workspace", owner);
            boolean transcript = path.startsWith("api/export/");
            connection.setReadTimeout(transcript ? 600000 : 60000);
            if (connection.getResponseCode() != 200) throw new IllegalStateException();
            boolean backup = path.startsWith("api/backup/");
            long expected = Long.parseLong(connection.getHeaderField("Content-Length"));
            if (backup && expected <= 0) throw new IllegalStateException();
            try (InputStream in = connection.getInputStream();
                 OutputStream out = getContentResolver().openOutputStream(destination, "w")) {
                if (out == null) throw new IllegalStateException();
                byte[] buffer = new byte[32768];
                long written = 0;
                for (int n; (n = in.read(buffer)) != -1;) {
                    out.write(buffer, 0, n);
                    written += n;
                }
                if (expected >= 0 && written != expected) throw new IllegalStateException();
            }
            toast(backup ? "已保存加密备份" : path.endsWith("/materials") ? "已导出项目资料" : transcript ? "已导出对话" : "已保存原件");
        } catch (Exception e) {
            toast("未能保存文件，请检查目标位置。");
        } finally {
            if (connection != null) connection.disconnect();
        }
    }

    private void toast(String text) {
        runOnUiThread(() -> {
            if (alive()) Toast.makeText(this, text, Toast.LENGTH_SHORT).show();
        });
    }

    private void back() {
        if (web == null) { moveTaskToBack(true); return; }
        web.evaluateJavascript("window.agentBack && window.agentBack()", result -> {
            if (!"true".equals(result)) moveTaskToBack(true);
        });
    }

    @Override public void onBackPressed() { back(); }
    @Override protected void onDestroy() {
        endLoginWait();
        speech.stop();
        scannerVisible = false;
        if (scanRequest != null) { scanRequest.deny(); scanRequest = null; }
        update.discard();
        finishChoice(null);
        if (web != null) {
            root.removeView(web);
            web.removeJavascriptInterface("PersonalAgent");
            web.destroy();
        }
        super.onDestroy();
    }
}
