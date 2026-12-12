package io.github.ann5t.personalagent;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;

import java.io.File;
import java.io.FileOutputStream;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** The provider secret in SQLite is sealed under a random key wrapped by Android Keystore. */
final class LocalKey {
    private static final String ALIAS = "personal-agent.device.v1";

    private LocalKey() {}

    static synchronized byte[] load(File directory) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        AtomicFile envelope = new AtomicFile(new File(directory, "device.envelope"));
        boolean present = envelope.getBaseFile().exists();
        if (!present && new File(directory, "assistant.sqlite3").exists()) {
            throw new IllegalStateException("Device key missing");
        }
        if (!store.containsAlias(ALIAS)) {
            if (present) throw new IllegalStateException("Device identity missing");
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build());
            generator.generateKey();
        }
        SecretKey key = (SecretKey) store.getKey(ALIAS, null);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        if (present) {
            byte[] raw = envelope.readFully();
            if (raw.length != 60) throw new IllegalStateException("Invalid device envelope");
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, raw, 0, 12));
            return cipher.doFinal(raw, 12, raw.length - 12);
        }
        cipher.init(Cipher.ENCRYPT_MODE, key);
        byte[] secret = new byte[32];
        new SecureRandom().nextBytes(secret);
        FileOutputStream stream = null;
        try {
            stream = envelope.startWrite();
            stream.write(cipher.getIV());
            stream.write(cipher.doFinal(secret));
            envelope.finishWrite(stream);
            return secret;
        } catch (Exception failure) {
            envelope.failWrite(stream);
            Arrays.fill(secret, (byte) 0);
            throw failure;
        }
    }
}
