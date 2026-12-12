package io.github.ann5t.personalagent;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileNotFoundException;
import java.util.UUID;

/** Each capture receives exactly one temporary URI. Only this cache directory is exposed. */
public final class CaptureProvider extends ContentProvider {
    static final String AUTHORITY = "io.github.ann5t.personalagent.capture";

    private static File directory(Context context) {
        return new File(context.getCacheDir(), "camera");
    }

    static Uri create(Context context) throws Exception {
        File folder = directory(context);
        if (!folder.isDirectory() && !folder.mkdir()) throw new FileNotFoundException();
        File photo = new File(folder, UUID.randomUUID().toString() + ".jpg");
        if (!photo.createNewFile()) throw new FileNotFoundException();
        return new Uri.Builder().scheme("content").authority(AUTHORITY).appendPath(photo.getName()).build();
    }

    static void prune(Context context) {
        File[] files = directory(context).listFiles();
        if (files == null) return;
        for (File f : files) {
            if (f.isFile() && f.lastModified() < System.currentTimeMillis() - 24 * 3600000L) f.delete();
        }
    }

    static File resolve(Context context, Uri uri) {
        String name = uri.getLastPathSegment();
        if (!AUTHORITY.equals(uri.getAuthority()) || uri.getPathSegments().size() != 1 ||
            name == null || !name.matches("[a-f0-9-]{36}\\.jpg")) {
            throw new SecurityException("Unknown capture");
        }
        return new File(directory(context), name);
    }

    @Override public boolean onCreate() { return true; }
    @Override public String getType(Uri uri) { return "image/jpeg"; }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        File file = resolve(getContext(), uri);
        if (!file.isFile()) throw new FileNotFoundException();
        int flags = mode.contains("w") ?
            ParcelFileDescriptor.MODE_READ_WRITE | ParcelFileDescriptor.MODE_TRUNCATE :
            ParcelFileDescriptor.MODE_READ_ONLY;
        return ParcelFileDescriptor.open(file, flags);
    }

    @Override public Cursor query(Uri uri, String[] columns, String selection, String[] args, String order) {
        File file = resolve(getContext(), uri);
        String[] names = columns == null ?
            new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE} : columns;
        MatrixCursor cursor = new MatrixCursor(names);
        MatrixCursor.RowBuilder row = cursor.newRow();
        for (String column : names) {
            if (OpenableColumns.DISPLAY_NAME.equals(column)) row.add("照片_" +
                new java.text.SimpleDateFormat("yyyyMMdd_HHmmss", java.util.Locale.ROOT)
                    .format(new java.util.Date(file.lastModified())) + ".jpg");
            else if (OpenableColumns.SIZE.equals(column)) row.add(file.length());
            else row.add(null);
        }
        return cursor;
    }

    @Override public int delete(Uri u, String s, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri u, ContentValues v, String s, String[] args) { throw new UnsupportedOperationException(); }
    @Override public Uri insert(Uri u, ContentValues v) { throw new UnsupportedOperationException(); }
}
