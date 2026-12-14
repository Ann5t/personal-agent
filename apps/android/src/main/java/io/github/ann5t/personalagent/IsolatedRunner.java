package io.github.ann5t.personalagent;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

// The Rust worker polls from a blocking thread. Neither the main thread nor
// the app's WebView receive the program, input bytes or result.
final class IsolatedRunner implements ServiceConnection {
    static volatile Context context;
    private final CompletableFuture<byte[]> result = new CompletableFuture<>();
    private final byte[] code;
    private final byte[] input;
    private volatile boolean closed;

    private IsolatedRunner(byte[] code, byte[] input) {
        this.code = code;
        this.input = input;
    }

    static IsolatedRunner start(byte[] code, byte[] input) {
        IsolatedRunner work = new IsolatedRunner(code, input);
        if (!context.bindService(new Intent(context, CalculationService.class), work,
                Context.BIND_AUTO_CREATE)) return null;
        return work;
    }

    @Override public void onServiceConnected(ComponentName name, IBinder binder) {
        if (closed || result.isDone()) return;
        new Thread(() -> {
            try {
                // Binder's transaction space is shared. Keep each parcel small,
                // including for a full 1 MiB user-selected input file.
                if (input != null) for (int i = 0; i < input.length; i += 65536) {
                    if (closed) return;
                    send(binder, CalculationService.APPEND, input, i, Math.min(65536, input.length - i));
                }
                if (!closed) result.complete(send(binder, CalculationService.RUN, code, 0, code.length));
            } catch (Exception e) {
                failed();
            }
        }, "isolated-calculation").start();
    }

    private static byte[] send(IBinder binder, int kind, byte[] bytes, int offset, int length)
            throws RemoteException {
        Parcel data = Parcel.obtain(), reply = Parcel.obtain();
        try {
            data.writeByteArray(bytes, offset, length);
            if (!binder.transact(kind, data, reply, 0)) throw new RemoteException();
            reply.readException();
            return kind == CalculationService.RUN ? reply.createByteArray() : null;
        } finally {
            data.recycle();
            reply.recycle();
        }
    }

    private void failed() { result.complete(new byte[]{2}); }
    @Override public void onServiceDisconnected(ComponentName name) { failed(); }
    @Override public void onBindingDied(ComponentName name) { failed(); }
    @Override public void onNullBinding(ComponentName name) { failed(); }

    byte[] poll() throws Exception {
        try {
            byte[] bytes = result.get(100, TimeUnit.MILLISECONDS);
            return bytes == null ? new byte[]{2} : bytes;
        } catch (TimeoutException pending) {
            return null;
        }
    }

    void close() {
        closed = true;
        context.unbindService(this);
    }
}
