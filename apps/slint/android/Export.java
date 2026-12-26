package lab.pa;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

final class Export {
    // Only the server-generated print job guarantees HTML, regardless of the filename.
    static String mimeType(int printRequest) {
        return printRequest != 0 ? "text/html" : "application/octet-stream";
    }

    interface Destination {
        OutputStream open() throws IOException;
    }

    // A provider may report its first error on close, even after a successful flush.
    static boolean copy(InputStream source, Destination destination) {
        try (InputStream in = source; OutputStream out = destination.open()) {
            if (out == null) return false;
            byte[] buffer = new byte[65536];
            int n;
            while ((n = in.read(buffer)) != -1) out.write(buffer, 0, n);
            out.flush();
        } catch (IOException | RuntimeException failed) {
            return false;
        }
        return true;
    }
}
