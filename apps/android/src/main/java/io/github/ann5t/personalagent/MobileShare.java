package io.github.ann5t.personalagent;

import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Process;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

/** One incoming system share. Keep the granted URIs on the native side until the user accepts. */
final class MobileShare {
    static final String MIME_PREFIX = "application/x-personal-agent-share-";
    private static final int MAX_FILES = 12;
    final String id = UUID.randomUUID().toString();
    private final String text;
    private final Uri[] files;

    private MobileShare(String text, List<Uri> files) {
        this.text = text;
        this.files = files.toArray(new Uri[0]);
    }

    static boolean handles(Intent intent) {
        return intent != null && (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0
            && (Intent.ACTION_SEND.equals(intent.getAction()) ||
                Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction()));
    }

    @SuppressWarnings("deprecation")
    static MobileShare read(Context app, Intent intent) {
        // Never coerce a ClipData item to text. Android may read the linked document.
        CharSequence extra = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
        String text = extra == null ? "" : extra.toString();
        if (text.codePointCount(0, text.length()) > 20000) throw new IllegalArgumentException();
        List<Uri> files = new ArrayList<>();
        if (intent.hasExtra(Intent.EXTRA_STREAM)) {
            if (Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction())) {
                ArrayList<?> incoming = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (incoming == null || incoming.isEmpty() || incoming.size() > MAX_FILES)
                    throw new IllegalArgumentException();
                for (Object value : incoming) add(app, files, value);
            } else {
                add(app, files, intent.getParcelableExtra(Intent.EXTRA_STREAM));
            }
        } else {
            ClipData data = intent.getClipData();
            if (data != null) {
                if (data.getItemCount() > MAX_FILES) throw new IllegalArgumentException();
                for (int i = 0; i < data.getItemCount(); i++) {
                    Uri uri = data.getItemAt(i).getUri();
                    if (uri != null) add(app, files, uri);
                }
            }
        }
        if (text.trim().isEmpty() && files.isEmpty()) throw new IllegalArgumentException();
        return new MobileShare(text, files);
    }

    private static void add(Context app, List<Uri> out, Object value) {
        if (!(value instanceof Uri)) throw new IllegalArgumentException();
        Uri uri = Uri.parse(value.toString());
        if (!readable(app, uri)) throw new SecurityException();
        if (!out.contains(uri)) out.add(uri);
    }

    private static boolean readable(Context app, Uri uri) {
        String authority = uri.getEncodedAuthority();
        return ContentResolver.SCHEME_CONTENT.equals(uri.getScheme()) && authority != null
            && authority.matches("[a-zA-Z0-9_.-]+") && !CaptureProvider.AUTHORITY.equals(authority)
            && app.checkUriPermission(uri, Process.myPid(), Process.myUid(),
                Intent.FLAG_GRANT_READ_URI_PERMISSION) == PackageManager.PERMISSION_GRANTED;
    }

    String preview() {
        return "{id:'" + id + "',count:" + files.length + ",text:" + JSONObject.quote(text) + "}";
    }

    Uri[] accepted(Context app, String accept) {
        if (!(MIME_PREFIX + id).equals(accept) || files.length == 0) return null;
        for (Uri uri : files) if (!readable(app, uri)) return null;
        return files.clone();
    }
}
