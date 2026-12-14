package io.github.ann5t.personalagent;

import android.app.Service;
import android.content.Intent;
import android.os.Binder;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.Process;
import android.os.RemoteException;
import java.io.ByteArrayOutputStream;
import java.util.concurrent.atomic.AtomicBoolean;

// This service has an isolated UID, no app credentials, and no access to the
// application database. One binding accepts a single approved calculation.
public final class CalculationService extends Service {
    static final int APPEND = IBinder.FIRST_CALL_TRANSACTION;
    static final int RUN = APPEND + 1;
    private static native byte[] calculate(byte[] script, byte[] input);
    private final Handler timer = new Handler(Looper.getMainLooper());

    @Override public IBinder onBind(Intent intent) {
        if (Process.myUid() == getApplicationInfo().uid
                || (Build.VERSION.SDK_INT >= 28 && !Process.isIsolated())) return null;
        System.loadLibrary("agent_mobile_runner");
        return new Binder() {
            private final ByteArrayOutputStream input = new ByteArrayOutputStream();
            private final AtomicBoolean used = new AtomicBoolean();

            @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags)
                    throws RemoteException {
                if (code != APPEND && code != RUN) return super.onTransact(code, data, reply, flags);
                if (used.get() || Binder.getCallingUid() != getApplicationInfo().uid) return false;
                byte[] bytes = data.createByteArray();
                if (bytes == null || bytes.length > 65536) return false;
                if (code == APPEND) {
                    if (input.size() + bytes.length > 1048576) return false;
                    input.write(bytes, 0, bytes.length);
                    reply.writeNoException();
                    return true;
                }
                if (bytes.length > 32768 || !used.compareAndSet(false, true)) return false;
                // This independent deadline covers parse time and non-yielding native work.
                timer.postDelayed(CalculationService.this::terminate, 20000);
                byte[] result = calculate(bytes, input.size() == 0 ? null : input.toByteArray());
                reply.writeNoException();
                reply.writeByteArray(result);
                return true;
            }
        };
    }

    @Override public boolean onUnbind(Intent intent) {
        terminate();
        return false;
    }

    private void terminate() {
        if (Process.myUid() != getApplicationInfo().uid) Process.killProcess(Process.myPid());
    }
}
